//! The accept loop's timeouts, over real sockets.
use std::time::{Duration, Instant};

use axum::Router;
use axum::routing::{get, post};
use tabby_core::config::HttpTimeouts;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

async fn start(timeouts: HttpTimeouts) -> (std::net::SocketAddr, tokio::sync::oneshot::Sender<()>) {
    let app = Router::new()
        .route("/", get(|| async { "ok" }))
        .route("/echo", post(|body: String| async move { body }))
        .route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                "late"
            }),
        );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    tokio::spawn(tabby_server::serve::run(listener, app, timeouts, async {
        let _ = rx.await;
    }));
    (addr, tx)
}

fn secs(header: u64, body: u64) -> HttpTimeouts {
    HttpTimeouts { header: Some(Duration::from_secs(header)), body: Some(Duration::from_secs(body)) }
}

/// Reads until the server closes the connection, returning what it sent and when it closed.
async fn until_closed(stream: &mut TcpStream, limit: Duration) -> (String, Option<Duration>) {
    let start = Instant::now();
    let mut out = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        match tokio::time::timeout(limit.saturating_sub(start.elapsed()), stream.read(&mut buf)).await {
            Ok(Ok(0)) | Ok(Err(_)) => return (String::from_utf8_lossy(&out).into_owned(), Some(start.elapsed())),
            Ok(Ok(n)) => out.extend_from_slice(&buf[..n]),
            Err(_) => return (String::from_utf8_lossy(&out).into_owned(), None),
        }
    }
}

#[tokio::test]
async fn slow_headers_are_cut_off() {
    let (addr, _stop) = start(secs(1, 30)).await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n").await.unwrap();
    let (_, closed) = until_closed(&mut s, Duration::from_secs(5)).await;
    assert!(closed.is_some_and(|t| t < Duration::from_secs(3)), "closed after {closed:?}");
}

#[tokio::test]
async fn idle_keep_alive_is_closed() {
    let (addr, _stop) = start(secs(1, 30)).await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
    let (out, closed) = until_closed(&mut s, Duration::from_secs(5)).await;
    assert!(out.starts_with("HTTP/1.1 200") && out.ends_with("ok"), "{out}");
    assert!(closed.is_some_and(|t| t < Duration::from_secs(3)), "closed after {closed:?}");
}

#[tokio::test]
async fn stalled_bodies_are_cut_off() {
    let (addr, _stop) = start(secs(30, 1)).await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(b"POST /echo HTTP/1.1\r\nHost: x\r\nContent-Length: 10\r\n\r\nabc").await.unwrap();
    let (out, closed) = until_closed(&mut s, Duration::from_secs(5)).await;
    assert!(closed.is_some_and(|t| t < Duration::from_secs(3)), "closed after {closed:?}");
    assert!(!out.contains("abc"), "{out}");
}

#[tokio::test]
async fn slow_handlers_are_not_cut_off() {
    // The handler takes longer than either timeout: they only bound reading the request
    let (addr, _stop) = start(secs(1, 1)).await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET /slow HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").await.unwrap();
    let (out, _) = until_closed(&mut s, Duration::from_secs(5)).await;
    assert!(out.starts_with("HTTP/1.1 200") && out.ends_with("late"), "{out}");
}

#[tokio::test]
async fn timeouts_can_be_turned_off() {
    let (addr, _stop) = start(HttpTimeouts { header: None, body: None }).await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n").await.unwrap();
    let (_, closed) = until_closed(&mut s, Duration::from_millis(1500)).await;
    assert_eq!(closed, None);
}
