//! B11 on its own: tracing caches per-callsite interest, so capturing logs races with tests on other threads.
mod common;

use std::sync::{Arc, Mutex};

use common::*;
use http::header;

/// Collects formatted log output.
#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Captured {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[tokio::test]
async fn b11_query_token_redacted_from_logs() {
    let env = env().await;
    let bug = fixture("bugs/B11.json");
    let path = bug["observed"]["request"]["path"].as_str().unwrap().replace("<alice-token>", ALICE);

    let captured = Captured::default();
    let writer = captured.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .with_writer(move || writer.clone())
        .finish();
    let (status, headers, _) = {
        let _guard = tracing::subscriber::set_default(subscriber);
        call(&env.app, "GET", &path, None, None).await
    };
    assert_eq!(u64::from(status.as_u16()), bug["expected"]["status"].as_u64().unwrap());
    assert_eq!(headers[header::REFERRER_POLICY], "same-origin");
    let logs = String::from_utf8(captured.0.lock().unwrap().clone()).unwrap();
    assert!(logs.contains("auth_token=[redacted]"), "request not logged: {logs}");
    assert!(!logs.contains(ALICE), "token in logs: {logs}");
}

