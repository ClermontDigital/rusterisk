//! Clients that are slow, many, or behind a proxy.

use std::{net::SocketAddr, sync::atomic::Ordering, time::Duration};

use rusterisk_server::config::Config;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

use crate::support::{PATIENCE, TestServer, exchange, until};

/// Long enough to notice something that should not happen, without making the tests slow.
const A_MOMENT: Duration = Duration::from_millis(100);

async fn connect(addr: SocketAddr, text: &str) -> TcpStream {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(text.as_bytes()).await.unwrap();
    stream
}

async fn healthz(addr: SocketAddr) -> u16 {
    let request = b"GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n";
    exchange(addr, request).await.status
}

/// Sends the head of a request such as `POST /path`, and returns once the server asks for the body.
async fn let_in(test: &TestServer, route: &str, token: &str, body: &str) -> TcpStream {
    let_in_for(test, "192.0.2.1", route, token, body).await
}

/// The same for a client behind a proxy.
async fn let_in_for(
    test: &TestServer,
    client: &str,
    route: &str,
    token: &str,
    body: &str,
) -> TcpStream {
    let head = format!(
        "{route} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nAuthorization: Bearer {token}\r\n\
         X-Forwarded-For: {client}\r\n\
         Content-Type: application/json\r\nContent-Length: {}\r\nExpect: 100-continue\r\n\r\n",
        body.len()
    );
    let mut stream = connect(test.addr(), &head).await;
    let mut answer = [0; 25];
    timeout(PATIENCE, stream.read_exact(&mut answer))
        .await
        .expect("the server asks for the body")
        .unwrap();
    assert_eq!(&answer, b"HTTP/1.1 100 Continue\r\n\r\n");
    stream
}

async fn finish(mut stream: TcpStream, body: &str) -> String {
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
        let mut stream = connect(test.addr(), text).await;
        let mut answer = Vec::new();
        // Ends when the server hangs up.
        let _ = timeout(PATIENCE, stream.read_to_end(&mut answer))
            .await
            .unwrap_or_else(|_| panic!("{text:?} keeps the connection open"));
        assert_eq!(answer.starts_with(b"HTTP/1.1 200"), text == answered);
    }
}

#[tokio::test]
async fn connections_above_the_limit_wait_for_their_turn() {
    let test = TestServer::with(|config| config.limits.connections = 2).await;
    let first = connect(test.addr(), "").await;
    let _second = connect(test.addr(), "").await;
    let third = healthz(test.addr());
    tokio::pin!(third);
    assert!(timeout(A_MOMENT, &mut third).await.is_err());
    drop(first);
    assert_eq!(timeout(PATIENCE, third).await.unwrap(), 200);
}

#[tokio::test]
async fn one_address_cannot_have_every_connection() {
    let test = TestServer::with(|config| config.limits.connections_per_address = 2).await;
    let first = connect(test.addr(), "").await;
    let _second = connect(test.addr(), "").await;
    let is_closed = async || {
        let mut one_more = TcpStream::connect(test.addr()).await.unwrap();
        let request = b"GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n";
        let _ = one_more.write_all(request).await;
        let mut answer = Vec::new();
        // At once, and not when its turn comes.
        let _ = timeout(PATIENCE, one_more.read_to_end(&mut answer))
            .await
            .expect("the server hangs up");
        answer.is_empty()
    };
    assert!(is_closed().await);
    drop(first);
    until(async || !is_closed().await).await;

    // Everyone comes through the proxy, so it may have more.
    let test = TestServer::with(|config| {
        config.limits.connections_per_address = 1;
        config.trusted_proxies = "127.0.0.1".parse().unwrap();
    })
    .await;
    let _first = connect(test.addr(), "").await;
    assert_eq!(healthz(test.addr()).await, 200);
}

/// The token of a new phone.
async fn phone(test: &TestServer) -> String {
    let phone = test.pair("101").await;
    phone["device_token"].as_str().unwrap().to_owned()
}

fn guess() -> Value {
    json!({"code": "x", "device_name": "Phone", "platform": "ios"})
}

/// Each kind of caller fills its own room, with a change that waits for Asterisk.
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
    let shared = &test.asterisk.shared;
    shared.slow_reload.store(true, Ordering::Relaxed);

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
        let reloads = test.asterisk.reloads();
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
            until(async || test.asterisk.reloads() > reloads).await;
            for (other, answer) in everyone {
                if other != who {
                    assert_eq!(ask(other).await, answer, "{other} beside {who}");
                }
            }
            // Not for refusals either, and not for the health check.
            let refused = test.call("GET", "/api/v1/status", "guess", Value::Null);
            assert_eq!(refused.await.status, 401);
            assert_eq!(healthz(test.addr()).await, 200);
            assert!(timeout(A_MOMENT, ask(who)).await.is_err(), "{who}");
            shared.finish_reload.add_permits(1);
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

/// The proxy may have any number of connections, so they do not limit its clients.
#[tokio::test]
async fn a_client_behind_a_proxy_cannot_leave_many_requests_unfinished() {
    let test = TestServer::with(|config: &mut Config| {
        config.limits.arriving_per_address = 2;
        config.trusted_proxies = "127.0.0.1".parse().unwrap();
    })
    .await;
    test.create("101").await;
    let phone = phone(&test).await;
    let push = json!({"provider": "fcm", "token": "a", "environment": "production"}).to_string();
    let guess = guess().to_string();
    let (here, there) = ("192.0.2.1", "192.0.2.2");
    // Whatever they are for, and in the name of a phone or not.
    let pairing = let_in_for(&test, here, "POST /api/v1/pair", "", &guess).await;
    let changing = let_in_for(&test, here, "PUT /api/v1/device/push", &phone, &push).await;
    assert_eq!(guess_through_a_proxy(&test, here).await, 429);
    // More in the front of the list does not make it someone else.
    let claims = format!("{there}, {here}");
    assert_eq!(guess_through_a_proxy(&test, &claims).await, 429);
    assert_eq!(guess_through_a_proxy(&test, there).await, 403);

    let answer = finish(changing, &push).await;
    assert!(answer.starts_with("HTTP/1.1 204"), "{answer}");
    assert_eq!(guess_through_a_proxy(&test, here).await, 403);
    // One that is given up counts no longer either.
    let _another = let_in_for(&test, here, "POST /api/v1/pair", "", &guess).await;
    assert_eq!(guess_through_a_proxy(&test, here).await, 429);
    drop(pairing);
    until(async || guess_through_a_proxy(&test, here).await == 403).await;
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
    let shared = &test.asterisk.shared;
    shared.slow_reload.store(true, Ordering::Relaxed);
    let reloads = test.asterisk.reloads();
    let guesses = async {
        until(async || test.asterisk.reloads() > reloads).await;
        let guess = guess().to_string();
        let mut waiting = Vec::new();
        for _ in 0..5 {
            let mut request = let_in(&test, "POST /api/v1/pair", "", &guess).await;
            request.write_all(guess.as_bytes()).await.unwrap();
            waiting.push(request);
        }
        sleep(A_MOMENT).await;
        shared.finish_reload.add_permits(1);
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
    let (addr, token) = (test.addr(), test.admin_token());
    let body = json!({"number": "101", "name": "Reception"}).to_string();
    let request = let_in(&test, "POST /api/v1/extensions", &token, &body).await;
    let answer = async {
        // Refused connections show that it is stopping.
        while TcpStream::connect(addr).await.is_ok() {
            sleep(Duration::from_millis(5)).await;
        }
        finish(request, &body).await
    };
    let (answer, ()) = tokio::join!(answer, test.stop());
    assert!(answer.starts_with("HTTP/1.1 201"), "{answer}");
    assert!(answer.contains("\"applied\":true"));
}

async fn guess_through_a_proxy(test: &TestServer, forwarded_for: &str) -> u16 {
    let body = json!({"code": "guess", "device_name": "Phone", "platform": "ios"}).to_string();
    let request = format!(
        "POST /api/v1/pair HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\
         X-Forwarded-For: {forwarded_for}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    exchange(test.addr(), request.as_bytes()).await.status
}

#[tokio::test]
async fn phones_behind_a_trusted_proxy_are_counted_one_by_one() {
    let test = TestServer::with(|config| {
        config.pair_attempts_per_minute = 1;
        config.trusted_proxies = "127.0.0.1".parse().unwrap();
    })
    .await;
    assert_eq!(guess_through_a_proxy(&test, "192.0.2.1").await, 403);
    assert_eq!(guess_through_a_proxy(&test, "192.0.2.1").await, 429);
    // What the client puts in front does not make it someone else.
    let claims = "203.0.113.5, 192.0.2.1";
    assert_eq!(guess_through_a_proxy(&test, claims).await, 429);
    assert_eq!(guess_through_a_proxy(&test, "192.0.2.2").await, 403);
}

#[tokio::test]
async fn anyone_else_cannot_claim_an_address() {
    let test = TestServer::with(|config| config.pair_attempts_per_minute = 1).await;
    assert_eq!(guess_through_a_proxy(&test, "192.0.2.1").await, 403);
    assert_eq!(guess_through_a_proxy(&test, "192.0.2.2").await, 429);
}
