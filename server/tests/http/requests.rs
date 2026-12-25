//! Which requests are answered at all, whatever they want.

use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    time::timeout,
};

use crate::support::{PATIENCE, Response, TestServer, exchange};

/// Everything that the server says until it hangs up, which it does by itself and not because
/// nobody says anything for a while.
async fn whole_answer(test: &TestServer, request: String) -> String {
    let (mut reader, mut writer) = test.connect().await.into_split();
    let writing = tokio::spawn(async move {
        // The server may hang up before it has read everything.
        let _ = writer.write_all(request.as_bytes()).await;
        writer
    });
    let mut answer = Vec::new();
    let _ = timeout(PATIENCE, reader.read_to_end(&mut answer))
        .await
        .expect("the server hangs up");
    writing.abort();
    String::from_utf8(answer).unwrap()
}

async fn patient() -> TestServer {
    TestServer::without_engine(|config| config.limits.head = PATIENCE * 10).await
}

async fn ask(test: &TestServer, request: &str) -> Response {
    let answer = exchange(test.connect().await, request.as_bytes());
    timeout(PATIENCE, answer)
        .await
        .expect("the server hangs up")
}

#[tokio::test]
async fn only_requests_for_this_site_are_answered() {
    let test = patient().await;
    for (request, status) in [
        ("GET /healthz HTTP/1.1\r\n", 400),
        ("GET /healthz HTTP/1.1\r\nHost: test\r\nHost: test\r\n", 400),
        (
            "GET /healthz HTTP/1.1\r\nHost: test\r\nHost: other\r\n",
            400,
        ),
        ("GET /healthz HTTP/1.0\r\nHost: test\r\n", 400),
        (
            "GET /healthz HTTP/1.0\r\nHost: test\r\nConnection: keep-alive\r\n",
            400,
        ),
        ("GET https://test/healthz HTTP/1.1\r\nHost: test\r\n", 400),
        ("GET http://other/healthz HTTP/1.1\r\nHost: test\r\n", 400),
        ("CONNECT test:443 HTTP/1.1\r\nHost: test\r\n", 400),
        ("OPTIONS * HTTP/1.1\r\nHost: test\r\n", 400),
        ("GET /healthz HTTP/1.1\r\nHost: other\r\n", 421),
        ("GET /healthz HTTP/1.1\r\nHost: test:8080\r\n", 421),
        ("GET /healthz HTTP/1.1\r\nHost: \r\n", 421),
        ("GET / HTTP/1.1\r\nHost: other\r\n", 421),
        ("GET /nothing HTTP/1.1\r\nHost: other\r\n", 421),
    ] {
        let answer = ask(&test, &format!("{request}\r\n")).await;
        assert_eq!(answer.status, status, "{request}");
        assert_eq!(answer.error(), "bad_request");
        assert!(answer.head.contains("connection: close"), "{answer:?}");
        assert!(answer.head.contains("x-content-type-options: nosniff"));
        assert!(
            answer
                .head
                .contains("cross-origin-opener-policy: same-origin")
        );
        assert!(answer.head.contains("x-robots-tag: noindex"));
    }
    for host in ["test", "TEST", "test:443"] {
        let request = format!("GET /healthz HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
        assert_eq!(ask(&test, &request).await.status, 200, "{host}");
    }
}

/// Two programs in a row could disagree about where such a request ends, and take what comes after
/// it for the request of somebody else.
#[tokio::test]
async fn nothing_follows_a_request_with_two_kinds_of_length() {
    let test = patient().await;
    let body = json!({"code": "guess", "device_name": "Phone", "platform": "ios"}).to_string();
    let body = format!("{:x}\r\n{body}\r\n0\r\n\r\n", body.len());
    let next = "GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n\r\n";
    let chunked = "Transfer-Encoding: chunked\r\n";
    let length = format!("Content-Length: {}\r\n", body.len());
    let short = "Content-Length: 0\r\n";
    for (lengths, answers) in [
        (chunked.to_owned(), 2),
        (format!("{chunked}{length}"), 1),
        (format!("{length}{chunked}"), 1),
        (format!("{chunked}{short}"), 1),
        (format!("{short}{chunked}"), 1),
    ] {
        let head = "POST /api/v1/pair HTTP/1.1\r\nHost: test\r\nContent-Type: application/json\r\n";
        let all = format!("{head}{lengths}\r\n{body}{next}");
        let answer = whole_answer(&test, all).await;
        assert!(answer.starts_with("HTTP/1.1 403"), "{lengths}: {answer}");
        let given = answer.matches("HTTP/1.1 ").count();
        assert_eq!(given, answers, "{lengths}: {answer}");
    }
}

#[tokio::test]
async fn a_head_has_a_limit() {
    let test = patient().await;
    let start = "GET /healthz HTTP/1.1\r\nHost: test\r\nConnection: close\r\n";
    let long = |length: usize| format!("{start}X: {}\r\n\r\n", "x".repeat(length));
    let many = |count: usize| format!("{start}{}\r\n", "X: x\r\n".repeat(count));
    let long_path = format!("GET /{} HTTP/1.1\r\nHost: test\r\n\r\n", "x".repeat(17_000));
    for (request, status) in [
        (long(15_000), 200),
        (long(17_000), 431),
        (long(1_000_000), 431),
        (long_path, 431),
        // Without an end.
        (format!("{start}X: {}", "x".repeat(17_000)), 431),
        (many(62), 200),
        (many(63), 431),
        (many(1000), 431),
    ] {
        let answer = whole_answer(&test, request).await;
        let wanted = format!("HTTP/1.1 {status} ");
        assert!(answer.starts_with(&wanted), "{status}: {answer}");
    }
}
