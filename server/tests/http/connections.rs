//! Clients that are slow or many, and the front that passes them on.

use std::{collections::VecDeque, time::Duration};

use rusterisk_server::{config::Config, http::listener::WebUsers};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::UnixStream,
    time::{sleep, timeout},
};

use crate::{
    fake_engine::Fault,
    support::{HERE, NOBODY, PATIENCE, TestServer, exchange, first_line, until},
};

/// Long enough to notice something that should not happen, without making the tests slow.
const A_MOMENT: Duration = Duration::from_millis(100);

const HEALTHZ: &str = "GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n";

async fn connect(test: &TestServer, text: &str) -> UnixStream {
    let mut stream = test.connect().await;
    stream.write_all(text.as_bytes()).await.unwrap();
    stream
}

async fn healthz(test: &TestServer) -> u16 {
    let stream = test.connect().await;
    exchange(stream, HEALTHZ.as_bytes()).await.status
}

/// Everything until the server hangs up.
async fn rest_of(mut stream: UnixStream) -> Vec<u8> {
    let mut answer = Vec::new();
    let _ = timeout(PATIENCE, stream.read_to_end(&mut answer))
        .await
        .expect("the server hangs up");
    answer
}

/// Sends the head of a request such as `POST /path`, and returns once the server asks for the body.
pub async fn let_in(test: &TestServer, route: &str, token: &str, body: &str) -> UnixStream {
    let_in_for(test, HERE, route, token, body).await
}

/// The same for a client somewhere else.
async fn let_in_for(
    test: &TestServer,
    client: &str,
    route: &str,
    token: &str,
    body: &str,
) -> UnixStream {
    let head = format!(
        "{route} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nAuthorization: Bearer {token}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nExpect: 100-continue\r\n\r\n",
        body.len()
    );
    let mut stream = test.connect_for(client).await;
    stream.write_all(head.as_bytes()).await.unwrap();
    let mut answer = [0; 25];
    timeout(PATIENCE, stream.read_exact(&mut answer))
        .await
        .expect("the server asks for the body")
        .unwrap();
    assert_eq!(&answer, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream
}

pub async fn finish(mut stream: UnixStream, body: &str) -> String {
    stream.write_all(body.as_bytes()).await.unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.unwrap();
    answer
}

#[tokio::test]
async fn a_client_that_does_not_finish_its_request_is_dropped() {
    let test = TestServer::with(|config| config.limits.head = A_MOMENT).await;
    let answered = "GET /healthz HTTP/1.1\r\nHost: test\r\n\r\n";
    for text in ["", "GET /healthz HTTP/1.1\r\nHost: te", answered] {
        let answer = rest_of(connect(&test, text).await).await;
        assert_eq!(answer.starts_with(b"HTTP/1.1 200"), text == answered);
    }
}

#[tokio::test]
async fn connections_above_the_limit_wait_for_their_turn() {
    let test = TestServer::with(|config| config.limits.connections = 2).await;
    let first = connect(&test, "").await;
    let _second = connect(&test, "").await;
    let third = healthz(&test);
    tokio::pin!(third);
    assert!(timeout(A_MOMENT, &mut third).await.is_err());
    drop(first);
    assert_eq!(timeout(PATIENCE, third).await.unwrap(), 200);
}

/// The front has 256 places, and shares them out among the clients. An office behind one router
/// looks like one client.
#[tokio::test]
async fn the_front_can_fill_all_its_places() {
    let test = TestServer::without_engine(|config| config.limits.head = PATIENCE * 10).await;
    let mut open = VecDeque::new();
    for _ in 0..256 {
        open.push_back(connect(&test, "").await);
    }
    let ask = async || {
        let mut stream = test.knock().await;
        let all = first_line(HERE) + HEALTHZ;
        let _ = stream.write_all(all.as_bytes()).await;
        rest_of(stream).await
    };
    // It closes one and opens another at once, and the server may see the new one first.
    let mut refused = 0;
    for _ in 0..500 {
        let mut new = test.knock().await;
        drop(open.pop_front());
        let all = first_line(HERE) + "GET /healthz HTTP/1.1\r\nHost: test\r\n\r\n";
        let _ = new.write_all(all.as_bytes()).await;
        let mut answer = [0; 12];
        let answered = new.read_exact(&mut answer).await;
        refused += u32::from(answered.is_err() || &answer != b"HTTP/1.1 200");
        open.push_back(new);
    }
    assert_eq!(refused, 0);

    // The few places more run out as well, once the server has noticed the last end.
    sleep(A_MOMENT).await;
    for _ in 0..8 {
        open.push_back(connect(&test, "").await);
    }
    assert_eq!(ask().await, b"");
    let last = open.pop_back().unwrap();
    assert_eq!(exchange(last, HEALTHZ.as_bytes()).await.status, 200);
    until(async || ask().await.starts_with(b"HTTP/1.1 200")).await;
}

// The front

#[tokio::test]
async fn a_connection_has_to_say_whose_it_is() {
    let test = TestServer::with(|config| config.limits.head = PATIENCE).await;
    let request = |line: &str| format!("{line}{HEALTHZ}");
    for wrong in [
        request(""),
        request("\n"),
        request("2 192.0.2.1 50000 1.3\n"),
        request("1 192.0.2.1 50000 1.3\r\n"),
        request("PROXY TCP4 192.0.2.1 192.0.2.2 50000 443\r\n"),
        "1".repeat(64),
    ] {
        let mut stream = test.knock().await;
        let _ = stream.write_all(wrong.as_bytes()).await;
        let answer = String::from_utf8(rest_of(stream).await).unwrap();
        assert_eq!(answer, "", "{wrong:?}");
    }
    // Only the first one counts, and the next is something that no client sends.
    let twice = first_line(HERE).repeat(2) + HEALTHZ;
    let mut stream = test.knock().await;
    stream.write_all(twice.as_bytes()).await.unwrap();
    assert!(rest_of(stream).await.starts_with(b"HTTP/1.1 400"));
}

/// The front may write it together with what the client sends, or in pieces.
#[tokio::test]
async fn the_first_line_can_come_in_any_pieces() {
    let test = TestServer::start().await;
    let all = first_line(HERE) + HEALTHZ;
    for size in [1, 7, 24, 40, all.len()] {
        let mut stream = test.knock().await;
        for piece in all.as_bytes().chunks(size) {
            stream.write_all(piece).await.unwrap();
            tokio::task::yield_now().await;
        }
        let answer = rest_of(stream).await;
        assert!(answer.starts_with(b"HTTP/1.1 200"), "{size}");
    }
}

/// Whoever says nothing keeps nobody else waiting, and not for long either.
#[tokio::test]
async fn a_connection_that_says_nothing_is_closed() {
    let test = TestServer::with(|config| config.limits.first_line = PATIENCE).await;
    let mut silent = Vec::new();
    for _ in 0..20 {
        silent.push(test.knock().await);
    }
    assert_eq!(timeout(PATIENCE / 2, healthz(&test)).await, Ok(200));

    let test = TestServer::without_engine(|config| {
        config.limits.first_line = A_MOMENT;
        config.limits.head = PATIENCE * 10;
    })
    .await;
    for said in ["", "1 192.0.2.1 50"] {
        let mut stream = test.knock().await;
        stream.write_all(said.as_bytes()).await.unwrap();
        assert_eq!(rest_of(stream).await, b"", "{said:?}");
    }
}

/// The kernel says who connects. What a connection says about itself does not count.
#[tokio::test]
async fn nobody_but_the_front_gets_in() {
    let test = TestServer::without_engine(|config| {
        config.web_users = WebUsers {
            front: NOBODY,
            own: NOBODY + 1,
        };
    })
    .await;
    let mut stream = test.knock().await;
    let all = first_line(HERE) + HEALTHZ;
    let _ = stream.write_all(all.as_bytes()).await;
    assert_eq!(rest_of(stream).await, b"");
}

/// The token of a new phone.
async fn phone(test: &TestServer) -> String {
    let phone = test.pair("101").await;
    phone["device_token"].as_str().unwrap().to_owned()
}

fn guess() -> Value {
    json!({"code": "x", "device_name": "Phone", "platform": "ios"})
}

/// Each kind of caller fills its own room, with a change that waits for the call engine.
#[tokio::test]
async fn nobody_can_use_up_the_room_of_others() {
    let test = TestServer::with(|config: &mut Config| {
        config.limits.requests = 1;
        config.limits.phones = 1;
        config.limits.pairings = 1;
    })
    .await;
    test.create("101").await;
    let (leaving, staying) = (phone(&test).await, phone(&test).await);
    let code = test.pairing_code("101").await;
    let admin = test.admin_token();
    test.engine.goes_wrong(Fault::IsSlow);

    let ask = async |who: &str| {
        let (path, token) = match who {
            "admin" => ("/api/v1/status", admin.as_str()),
            "phone" => ("/api/v1/device/calls/x", staying.as_str()),
            _ => return test.call("POST", "/api/v1/pair", "", guess()).await.status,
        };
        test.call("GET", path, token, Value::Null).await.status
    };
    let everyone = [("admin", 200), ("phone", 404), ("pairing", 403)];
    for (who, _) in everyone {
        let asked = test.engine.asked().len();
        let change = async {
            match who {
                "admin" => test.create("102").await["applied"].clone(),
                "phone" => {
                    let left = test.call("DELETE", "/api/v1/device", &leaving, Value::Null);
                    left.await.json()["applied"].clone()
                }
                _ => test.pair_with(&code).await.json()["applied"].clone(),
            }
        };
        let others = async {
            until(async || test.engine.asked().len() > asked).await;
            for (other, answer) in everyone {
                if other != who {
                    assert_eq!(ask(other).await, answer, "{other} beside {who}");
                }
            }
            // Not for refusals either, and not for the health check.
            let refused = test.call("GET", "/api/v1/status", "guess", Value::Null);
            assert_eq!(refused.await.status, 401);
            assert_eq!(healthz(&test).await, 200);
            assert!(timeout(A_MOMENT, ask(who)).await.is_err(), "{who}");
            test.engine.answers();
        };
        let (applied, ()) = tokio::join!(change, others);
        assert_eq!(applied, json!(true), "{who}");
    }
}

#[tokio::test]
async fn a_request_that_is_still_arriving_takes_no_room() {
    let test = TestServer::with(|config: &mut Config| {
        config.limits.requests = 1;
        config.limits.phones = 1;
        config.limits.pairings = 1;
    })
    .await;
    test.create("101").await;
    let (admin, phone) = (test.admin_token(), phone(&test).await);
    let push = json!({"provider": "fcm", "token": "a", "environment": "production"}).to_string();
    let new = json!({"number": "102", "name": "Reception"}).to_string();
    let guess = guess().to_string();
    let creating = let_in(&test, "POST /api/v1/extensions", &admin, &new).await;
    let changing = let_in(&test, "PUT /api/v1/device/push", &phone, &push).await;
    let pairing = let_in(&test, "POST /api/v1/pair", "", &guess).await;

    let status = test.call("GET", "/api/v1/status", &admin, Value::Null);
    assert_eq!(status.await.status, 200);
    let call = test.call("GET", "/api/v1/device/calls/x", &phone, Value::Null);
    assert_eq!(call.await.status, 404);
    assert_eq!(test.pair_with("x").await.status, 403);

    for (request, body, expected) in [
        (creating, new, "HTTP/1.1 201"),
        (changing, push, "HTTP/1.1 204"),
        (pairing, guess, "HTTP/1.1 403"),
    ] {
        let answer = finish(request, &body).await;
        assert!(answer.starts_with(expected), "{answer}");
    }
}

/// Whoever has a lost phone could otherwise still change something for half a minute.
#[tokio::test]
async fn a_request_does_not_outlive_its_phone() {
    let test = TestServer::start().await;
    test.create("101").await;
    let phone = test.pair("101").await;
    let token = phone["device_token"].as_str().unwrap();
    let push = json!({"provider": "fcm", "token": "a", "environment": "production"}).to_string();
    let changing = let_in(&test, "PUT /api/v1/device/push", token, &push).await;
    let path = format!(
        "/api/v1/devices/{}",
        phone["sip"]["username"].as_str().unwrap()
    );
    assert_eq!(test.admin("DELETE", &path, Value::Null).await.status, 200);
    let answer = finish(changing, &push).await;
    assert!(answer.starts_with("HTTP/1.1 401"), "{answer}");
}

#[tokio::test]
async fn a_client_cannot_leave_many_requests_unfinished() {
    let test = TestServer::with(|config| config.limits.arriving_per_address = 2).await;
    test.create("101").await;
    let phone = phone(&test).await;
    let push = json!({"provider": "fcm", "token": "a", "environment": "production"}).to_string();
    let guess = guess().to_string();
    let (here, there) = ("192.0.2.1", "192.0.2.2");
    // Whatever they are for, and in the name of a phone or not.
    let pairing = let_in_for(&test, here, "POST /api/v1/pair", "", &guess).await;
    let changing = let_in_for(&test, here, "PUT /api/v1/device/push", &phone, &push).await;
    assert_eq!(guess_from(&test, here).await, 429);
    assert_eq!(guess_from(&test, there).await, 403);

    let answer = finish(changing, &push).await;
    assert!(answer.starts_with("HTTP/1.1 204"), "{answer}");
    assert_eq!(guess_from(&test, here).await, 403);
    // One that is given up counts no longer either.
    let _another = let_in_for(&test, here, "POST /api/v1/pair", "", &guess).await;
    assert_eq!(guess_from(&test, here).await, 429);
    drop(pairing);
    until(async || guess_from(&test, here).await == 403).await;
}

#[tokio::test]
async fn one_client_has_32_places_for_requests_on_their_way() {
    let test = TestServer::with(|config| config.limits.head = PATIENCE).await;
    let guess = guess().to_string();
    let mut open = Vec::new();
    for _ in 0..32 {
        open.push(let_in_for(&test, "192.0.2.1", "POST /api/v1/pair", "", &guess).await);
    }
    assert_eq!(guess_from(&test, "192.0.2.1").await, 429);
    assert_eq!(guess_from(&test, "192.0.2.2").await, 403);
}

/// Whatever the next one is for. To find out who is asking is work as well.
#[tokio::test]
async fn one_client_has_64_requests_at_the_same_time() {
    // Without room for pairing, all of these wait.
    let test = TestServer::without_engine(|config| config.limits.pairings = 0).await;
    let ask = async |client: &str, path: &str| {
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\
             Authorization: Bearer guess\r\n\r\n"
        );
        let stream = test.connect_for(client).await;
        exchange(stream, request.as_bytes()).await
    };
    let guess = guess().to_string();
    let (here, there) = ("192.0.2.1", "192.0.2.2");
    let mut waiting = Vec::new();
    for _ in 0..64 {
        let mut pairing = let_in_for(&test, here, "POST /api/v1/pair", "", &guess).await;
        pairing.write_all(guess.as_bytes()).await.unwrap();
        waiting.push(pairing);
    }
    for (path, status) in [("/api/v1/status", 401), ("/api/v1/session", 200)] {
        let refused = ask(here, path).await;
        assert_eq!(
            (refused.status, refused.error()),
            (429, "too_many_requests".into())
        );
        assert!(refused.head.contains("retry-after: 1"), "{refused:?}");
        assert_eq!(ask(there, path).await.status, status);
    }
    waiting.pop();
    until(async || ask(here, "/api/v1/status").await.status == 401).await;
}

/// Not only until all of it has arrived. Most of the work comes afterwards.
#[tokio::test]
async fn a_request_counts_until_it_is_answered() {
    let test = TestServer::with(|config| config.limits.requests_per_address = 2).await;
    let admin = test.admin_token();
    test.engine.goes_wrong(Fault::IsSlow);
    let status_from = async |client: &str| {
        let request = format!(
            "GET /api/v1/status HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\
             Authorization: Bearer {admin}\r\n\r\n"
        );
        let stream = test.connect_for(client).await;
        exchange(stream, request.as_bytes()).await.status
    };
    let (here, there) = ("192.0.2.1", "192.0.2.2");
    let mut waiting = Vec::new();
    for number in ["101", "102"] {
        let new = json!({"number": number, "name": "Reception"}).to_string();
        let mut creating = let_in_for(&test, here, "POST /api/v1/extensions", &admin, &new).await;
        creating.write_all(new.as_bytes()).await.unwrap();
        waiting.push(creating);
    }
    // Both changes are made, and the engine says nothing about them.
    until(async || {
        let extensions = test.admin("GET", "/api/v1/extensions", Value::Null).await;
        extensions.body.contains("\"102\"") && extensions.body.contains("\"101\"")
    })
    .await;
    assert_eq!(status_from(here).await, 429);
    assert_eq!(status_from(there).await, 200);
    for creating in waiting {
        test.engine.answers();
        test.engine.answers();
        let answer = finish(creating, "").await;
        assert!(answer.starts_with("HTTP/1.1 201"), "{answer}");
    }
    until(async || status_from(here).await == 200).await;
}

/// All of them pass the first check, because none has failed yet.
#[tokio::test]
async fn guesses_that_wait_for_a_turn_are_checked_again() {
    let test = TestServer::with(|config: &mut Config| {
        config.limits.pairings = 1;
        config.pair_attempts_per_minute = 1;
    })
    .await;
    test.create("101").await;
    let code = test.pairing_code("101").await;
    test.engine.goes_wrong(Fault::IsSlow);
    let asked = test.engine.asked().len();
    let guesses = async {
        until(async || test.engine.asked().len() > asked).await;
        let guess = guess().to_string();
        let mut waiting = Vec::new();
        for _ in 0..5 {
            let mut request = let_in(&test, "POST /api/v1/pair", "", &guess).await;
            request.write_all(guess.as_bytes()).await.unwrap();
            waiting.push(request);
        }
        sleep(A_MOMENT).await;
        test.engine.answers();
        let mut answers = Vec::new();
        for request in waiting {
            answers.push(finish(request, "").await[9..12].to_owned());
        }
        answers.sort();
        answers
    };
    let (paired, answers) = tokio::join!(test.pair_with(&code), guesses);
    assert_eq!(paired.status, 201);
    assert_eq!(answers, ["403", "429", "429", "429", "429"]);
}

#[tokio::test]
async fn a_request_in_progress_is_finished_before_the_service_stops() {
    let mut test = TestServer::start().await;
    let (socket, token) = (test.config.web_socket.clone(), test.admin_token());
    let body = json!({"number": "101", "name": "Reception"}).to_string();
    let request = let_in(&test, "POST /api/v1/extensions", &token, &body).await;
    let answer = async {
        // Refused connections show that it is stopping.
        while UnixStream::connect(&socket).await.is_ok() {
            sleep(Duration::from_millis(5)).await;
        }
        finish(request, &body).await
    };
    let (answer, ()) = tokio::join!(answer, test.stop());
    assert!(answer.starts_with("HTTP/1.1 201"), "{answer}");
    assert!(answer.contains("\"applied\":true"));
}

async fn guess_from(test: &TestServer, client: &str) -> u16 {
    guess_with(test, client, "").await
}

async fn guess_with(test: &TestServer, client: &str, header: &str) -> u16 {
    let body = guess().to_string();
    let request = format!(
        "POST /api/v1/pair HTTP/1.1\r\nHost: test\r\nConnection: close\r\n{header}\
         Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    let stream = test.connect_for(client).await;
    exchange(stream, request.as_bytes()).await.status
}

#[tokio::test]
async fn clients_are_counted_by_the_address_in_the_first_line() {
    let test = TestServer::with(|config| config.pair_attempts_per_minute = 1).await;
    assert_eq!(guess_from(&test, "192.0.2.1").await, 403);
    assert_eq!(guess_from(&test, "192.0.2.1").await, 429);
    assert_eq!(guess_from(&test, "192.0.2.2").await, 403);
    // What a client says about itself makes it nobody else.
    for header in [
        "X-Forwarded-For: 192.0.2.9\r\n",
        "X-Real-IP: 192.0.2.9\r\n",
        "Forwarded: for=192.0.2.9\r\n",
        "X-Forwarded-For: 192.0.2.9\r\nX-Forwarded-For: 192.0.2.9, 127.0.0.1\r\n",
    ] {
        assert_eq!(guess_with(&test, "192.0.2.1", header).await, 429);
    }
    assert_eq!(guess_from(&test, "192.0.2.9").await, 403);
}
