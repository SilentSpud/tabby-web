//! Pages outside the Leptos UI: the Tabby embed and the `/go/` links (plan §3.8).
use std::path::Path as FsPath;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tabby_core::config::Settings;

use crate::AppState;

const NOT_FOUND: &str = "<!doctype html>\n<html lang=\"en\">\n<head>\n  <title>Not Found</title>\n</head>\n<body>\n  <h1>Not Found</h1><p>The requested resource was not found on this server.</p>\n</body>\n</html>\n";

/// Moved here from the Node SSR server. The privacy policy and terms were the hosted tabby.sh service's.
const HARDLINKS: &[(&str, &str)] =
    &[("cwd-detection", "https://github.com/SilentSpud/tabby/blob/master/docs/cwd-detection.md")];

/// Only this instance may frame the terminal page.
const FRAME_POLICY: &str = "frame-ancestors 'self';";

pub struct WebAssets {
    pub terminal: Option<String>,
}

impl WebAssets {
    /// Reads `terminal.html` from the Leptos site root (copied there from `public/`).
    pub fn load(_settings: &Settings, root: &FsPath) -> Self {
        let read = |name: &str| {
            let text = std::fs::read_to_string(root.join(name));
            if text.is_err() {
                tracing::warn!("{} is missing from {}", name, root.display());
            }
            text.ok()
        };
        WebAssets { terminal: read("terminal.html") }
    }
}

/// Django's `HttpResponseRedirect`: 302 with an empty HTML body.
pub fn found(location: &str) -> Response {
    match HeaderValue::from_str(location) {
        Ok(loc) => (
            StatusCode::FOUND,
            [(header::LOCATION, loc), (header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"))],
        )
            .into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

pub fn not_found() -> Response {
    (StatusCode::NOT_FOUND, [(header::CONTENT_TYPE, "text/html")], NOT_FOUND).into_response()
}

fn html(page: Option<&String>) -> Response {
    match page {
        Some(body) => ([(header::CONTENT_TYPE, "text/html")], body.clone()).into_response(),
        None => not_found(),
    }
}

fn embeddable(page: Option<&String>) -> Response {
    let mut res = html(page);
    if res.status().is_success() {
        let h = res.headers_mut();
        h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(FRAME_POLICY));
        h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    }
    res
}

async fn terminal(State(state): State<AppState>) -> Response {
    embeddable(state.web.terminal.as_ref())
}

async fn go(Path(key): Path<String>) -> Response {
    match HARDLINKS.iter().find(|(k, _)| *k == key) {
        Some((_, url)) => found(url),
        None => not_found(),
    }
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/terminal", get(terminal)).route("/go/{key}", get(go))
}
