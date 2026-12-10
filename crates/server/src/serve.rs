//! The accept loop: `axum::serve` with the timeouts it doesn't expose (slowloris protection).
use std::future::Future;
use std::pin::pin;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use http::Request;
use hyper::body::Incoming;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::conn::auto::Builder;
use hyper_util::server::graceful::GracefulShutdown;
use hyper_util::service::TowerToHyperService;
use tabby_core::config::HttpTimeouts;
use tokio::net::TcpListener;
use tower::ServiceExt;
use tower_http::timeout::TimeoutBody;

/// How long open requests get to finish after the shutdown signal.
const DRAIN: Duration = Duration::from_secs(10);

/// Serves `app` until `shutdown` resolves. Upgraded connections (WebSockets) are past the header and body
/// timeouts, which only apply to reading requests: responses can stream for as long as they like.
pub async fn run(listener: TcpListener, app: Router, timeouts: HttpTimeouts, shutdown: impl Future<Output = ()>) {
    let mut builder = Builder::new(TokioExecutor::new());
    builder.http1().timer(TokioTimer::new()).header_read_timeout(timeouts.header);
    // h2 has no header timeout; pings at least drop peers that went away
    builder.http2().timer(TokioTimer::new()).keep_alive_interval(timeouts.header).enable_connect_protocol();
    let graceful = GracefulShutdown::new();
    let mut shutdown = pin!(shutdown);
    loop {
        let (stream, peer) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(e) => {
                    // Usually EMFILE or a connection reset before accept: back off instead of spinning
                    tracing::debug!("accept failed: {e}");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            () = &mut shutdown => break,
        };
        let _ = stream.set_nodelay(true);
        let body_timeout = timeouts.body;
        let service = app.clone().map_request(move |mut req: Request<Incoming>| {
            // What `into_make_service_with_connect_info` would add: the per-IP gateway limit reads it
            req.extensions_mut().insert(ConnectInfo(peer));
            req.map(|body| match body_timeout {
                Some(t) => Body::new(TimeoutBody::new(t, body)),
                None => Body::new(body),
            })
        });
        let conn = builder.serve_connection_with_upgrades(TokioIo::new(stream), TowerToHyperService::new(service));
        let conn = graceful.watch(conn.into_owned());
        tokio::spawn(async move {
            if let Err(e) = conn.await {
                tracing::trace!("connection ended: {e}");
            }
        });
    }
    drop(listener);
    if tokio::time::timeout(DRAIN, graceful.shutdown()).await.is_err() {
        tracing::warn!("requests still open {}s after shutdown; dropping them", DRAIN.as_secs());
    }
}
