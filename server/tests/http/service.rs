use std::time::Duration;

use serde_json::json;
use tokio::{net::TcpStream, time::timeout};

use crate::support::TestServer;

#[tokio::test]
async fn healthz_answers_ok() {
    let test = TestServer::start().await;
    let response = test.send("GET", "/healthz").await;
    assert_eq!(response.status, 200);
    assert_eq!(response.json(), json!({"status": "ok"}));
}

#[tokio::test]
async fn shutdown_stops_listening_and_does_not_hang() {
    let test = TestServer::start().await;
    let addr = test.server.addr();
    let _idle = TcpStream::connect(addr).await.unwrap();
    timeout(Duration::from_secs(5), test.server.shutdown())
        .await
        .expect("shutdown finishes");
    assert!(TcpStream::connect(addr).await.is_err());
}
