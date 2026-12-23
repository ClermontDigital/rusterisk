//! Clients that are slow, many, or behind a proxy.

use std::{net::SocketAddr, time::Duration};

use rusterisk_server::config::Config;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::{sleep, timeout},
};

use crate::support::{PATIENCE, TestServer, exchange};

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

/// Sends the head of a request, and returns once the server has let it in and asks for the body.
async fn let_in(test: &TestServer, path: &str, token: &str, body: &str) -> TcpStream {
    let head = format!(
        "POST {path} HTTP/1.1\r\nHost: test\r\nConnection: close\r\nAuthorization: Bearer {token}\r\n\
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
async fn strangers_cannot_use_up_the_room_for_the_admin() {
    let test = TestServer::with(|config: &mut Config| {
        config.limits.requests = 1;
        config.limits.pairings = 1;
    })
    .await;
    let token = test.admin_token();
    let status = async || {
        let status = test.call("GET", "/api/v1/status", &token, Value::Null);
        status.await.status
    };
    let guess = json!({"code": "x", "device_name": "Phone", "platform": "ios"}).to_string();
    let pairing = let_in(&test, "/api/v1/pair", "", &guess).await;
    assert_eq!(status().await, 200);

    let body = json!({"number": "101", "name": "Reception"}).to_string();
    let creating = let_in(&test, "/api/v1/extensions", &token, &body).await;
    // The room is taken, but not for refusals and not for the health check.
    let refused = test.call("GET", "/api/v1/status", "guess", Value::Null);
    assert_eq!(refused.await.status, 401);
    assert_eq!(healthz(test.addr()).await, 200);
    let (next, next_pairing) = (status(), test.pair_with("x"));
    tokio::pin!(next, next_pairing);
    assert!(timeout(A_MOMENT, &mut next).await.is_err());
    assert!(timeout(A_MOMENT, &mut next_pairing).await.is_err());

    assert!(finish(creating, &body).await.starts_with("HTTP/1.1 201"));
    assert_eq!(next.await, 200);
    assert!(finish(pairing, &guess).await.starts_with("HTTP/1.1 403"));
    assert_eq!(next_pairing.await.status, 403);
}

#[tokio::test]
async fn a_request_in_progress_is_finished_before_the_service_stops() {
    let mut test = TestServer::start().await;
    let (addr, token) = (test.addr(), test.admin_token());
    let body = json!({"number": "101", "name": "Reception"}).to_string();
    let request = let_in(&test, "/api/v1/extensions", &token, &body).await;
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
