//! The Angular build's pages and assets (plan §3.8, Phase 1).
use std::path::PathBuf;

use axum::Router;
use axum::extract::{Path, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use tabby_core::config::Settings;
use tower_http::services::ServeDir;
use tower_http::set_header::SetResponseHeaderLayer;

use crate::AppState;

const NOT_FOUND: &str = "<!doctype html>\n<html lang=\"en\">\n<head>\n  <title>Not Found</title>\n</head>\n<body>\n  <h1>Not Found</h1><p>The requested resource was not found on this server.</p>\n</body>\n</html>\n";

/// Moved here from the Node SSR server.
const HARDLINKS: &[(&str, &str)] = &[
    ("cwd-detection", "https://github.com/Eugeny/tabby/wiki/Shell-working-directory-reporting"),
    ("privacy-policy", "https://github.com/Eugeny/tabby/wiki/Privacy-Policy-for-Tabby-Web"),
    ("terms-of-use", "https://github.com/Eugeny/tabby/wiki/Terms-of-Use-of-Tabby-Web"),
];

pub struct WebAssets {
    pub root: PathBuf,
    /// `index.html` with `{{backendURL}}` filled in once at startup.
    pub index: Option<String>,
    pub terminal: Option<String>,
    pub demo: Option<String>,
    /// `Content-Security-Policy` for the pages Tabby embeds.
    pub frame_policy: String,
}

impl WebAssets {
    pub fn load(settings: &Settings) -> Self {
        let root = settings.frontend_build_dir.clone();
        let read = |name: &str| {
            let text = std::fs::read_to_string(root.join(name));
            if text.is_err() {
                tracing::warn!("{} is missing from {}", name, root.display());
            }
            text.ok()
        };
        let backend = settings.backend_url.as_ref().map(|u| u.as_str().trim_end_matches('/').to_owned());
        let index = read("index.html").map(|html| html.replace("{{backendURL}}", backend.as_deref().unwrap_or("")));
        let frame_policy = if settings.allow_tabby_sh_embed {
            "frame-ancestors 'self' https://tabby.sh;".to_owned()
        } else {
            "frame-ancestors 'self';".to_owned()
        };
        WebAssets { index, terminal: read("terminal.html"), demo: read("demo.html"), frame_policy, root }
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

async fn index(State(state): State<AppState>) -> Response {
    if state.settings.frontend_url.is_some() {
        return found(&state.settings.login_redirect_url());
    }
    html(state.web.index.as_ref())
}

fn embeddable(state: &AppState, page: Option<&String>) -> Response {
    let mut res = html(page);
    if res.status().is_success() {
        let h = res.headers_mut();
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_str(&state.web.frame_policy).expect("static policy"),
        );
        // `ALLOW-FROM` (Django's /demo value) is ignored by every current browser; the CSP decides
        h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("SAMEORIGIN"));
    }
    res
}

async fn terminal(State(state): State<AppState>) -> Response {
    embeddable(&state, state.web.terminal.as_ref())
}

async fn demo(State(state): State<AppState>) -> Response {
    embeddable(&state, state.web.demo.as_ref())
}

async fn go(Path(key): Path<String>) -> Response {
    match HARDLINKS.iter().find(|(k, _)| *k == key) {
        Some((_, url)) => found(url),
        None => not_found(),
    }
}

pub fn routes(state: &AppState) -> Router<AppState> {
    let assets = ServeDir::new(&state.web.root).fallback(axum::routing::any(|| async { not_found() }));
    let mut router = Router::new();
    for path in ["/", "/login", "/app", "/about", "/about/features"] {
        router = router.route(path, get(index));
    }
    router
        .route("/terminal", get(terminal))
        .route("/demo", get(demo))
        .route("/go/{key}", get(go))
        .nest_service(
            "/static",
            tower::ServiceBuilder::new()
                .layer(SetResponseHeaderLayer::if_not_present(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("max-age=60, public"),
                ))
                .service(assets),
        )
}
