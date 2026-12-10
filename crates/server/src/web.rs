//! Pages outside the Leptos UI: the Tabby embed and the `/go/` links (plan §3.8).
use std::path::Path as FsPath;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tabby_core::versions::{self, AppVersion};

use tower_http::set_header::SetResponseHeaderLayer;

use crate::{AppState, security};

const NOT_FOUND: &str = "<!doctype html>\n<html lang=\"en\">\n<head>\n  <title>Not Found</title>\n</head>\n<body>\n  <h1>Not Found</h1><p>The requested resource was not found on this server.</p>\n</body>\n</html>\n";

/// Moved here from the Node SSR server. The privacy policy and terms were the hosted tabby.sh service's.
const HARDLINKS: &[(&str, &str)] =
    &[("cwd-detection", "https://github.com/SilentSpud/tabby/blob/master/docs/cwd-detection.md")];

/// The Tabby app, built by `webapp/` into `public/tabby-app/` and copied into the Leptos site root from there.
pub struct WebAssets {
    /// `tabby-app/index.html`, served as `/terminal`; its scripts and styles load from `/tabby-app/`.
    pub terminal: Option<String>,
    pub app: Option<AppVersion>,
}

impl WebAssets {
    pub fn load(root: &FsPath) -> Self {
        let app_dir = root.join("tabby-app");
        let terminal = std::fs::read_to_string(app_dir.join("index.html"));
        if terminal.is_err() {
            tracing::warn!("{} is missing", app_dir.join("index.html").display());
        }
        WebAssets { terminal: terminal.ok(), app: versions::bundled(&app_dir) }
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

async fn terminal(State(state): State<AppState>) -> Response {
    let mut res = html(state.web.terminal.as_ref());
    // Names the app's hashed bundles, so a cached copy would keep loading the previous deploy's
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

async fn go(Path(key): Path<String>) -> Response {
    match HARDLINKS.iter().find(|(k, _)| *k == key) {
        Some((_, url)) => found(url),
        None => not_found(),
    }
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/go/{key}", get(go))
}

/// `/terminal` and `/tabby-app/`: the Tabby app the page frames, under [`security::terminal_csp`]. Mounted on
/// the main origin, or alone on `APP_ORIGIN` (which then serves nothing else).
pub fn terminal_routes(state: &AppState) -> Router<AppState> {
    let csp = HeaderValue::from_str(&security::terminal_csp(&state.settings)).expect("ASCII policy");
    let router = Router::new()
        .route("/terminal", get(terminal))
        .merge(tabby_app::server::terminal_assets(&state.leptos, csp.clone()))
        .layer(SetResponseHeaderLayer::overriding(header::CONTENT_SECURITY_POLICY, csp));
    match state.settings.app_origin {
        // X-Frame-Options can't name another origin; frame-ancestors in the policy does
        Some(_) => router,
        None => router
            .layer(SetResponseHeaderLayer::overriding(header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"))),
    }
}

/// Everything the app origin answers besides the app: its root sends visitors to the site.
pub fn app_origin_fallback(state: &AppState) -> Router<AppState> {
    let site = state.settings.app_origin.as_ref().map(|o| o.site.clone()).unwrap_or_default();
    terminal_routes(state).route("/", get(move || async move { found(&site) })).fallback(|| async { not_found() })
}
