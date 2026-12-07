//! What the server mounts: SSR routes, the `/_sf/` server-function endpoint and the built assets (plan §3.8, §4.5).
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{FromRef, State};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use http::{HeaderMap, Request, StatusCode, header};
use leptos::prelude::*;
use leptos_axum::{LeptosRoutes, generate_route_list, handle_server_fns_with_context};
use tower_http::services::{ServeDir, ServeFile};

use crate::api::backend::Backend;
use crate::{App, shell};

pub use crate::api::backend::Viewer;

/// Everything [`router`] needs from the server.
pub struct UiOptions {
    /// From `leptos::config::get_configuration` (Cargo.toml metadata, overridable with `LEPTOS_*` env vars).
    pub leptos: LeptosOptions,
    pub backend: Arc<Backend>,
    /// Extra origins allowed to call server functions, e.g. `BACKEND_URL` behind a proxy (`scheme://host[:port]`).
    pub trusted_origins: Vec<String>,
}

#[derive(Clone)]
struct UiState {
    leptos: LeptosOptions,
    backend: Arc<Backend>,
    trusted: Arc<Vec<String>>,
}

impl FromRef<UiState> for LeptosOptions {
    fn from_ref(s: &UiState) -> Self {
        s.leptos.clone()
    }
}

/// `/`, `/app`, `/login`, `/admin/*` (SSR), `POST /_sf/*`, and the site's `/pkg`, `/bridge`, `/fonts`,
/// `/logo.svg`, `/favicon.png`. The caller must put a [`Viewer`] in each request's extensions, from the
/// session only, before these routes run.
pub fn router<S: Clone + Send + Sync + 'static>(opts: UiOptions) -> Router<S> {
    let site = PathBuf::from(opts.leptos.site_root.as_ref());
    let pkg = site.join(opts.leptos.site_pkg_dir.as_ref());
    let state = UiState {
        leptos: opts.leptos.clone(),
        backend: opts.backend.clone(),
        trusted: Arc::new(opts.trusted_origins),
    };
    let backend = opts.backend;
    let leptos = opts.leptos;
    Router::new()
        .route("/_sf/{*fn_name}", post(server_fn_handler))
        .leptos_routes_with_context(
            &state,
            generate_route_list(App),
            move || provide_context(backend.clone()),
            move || shell(leptos.clone()),
        )
        .nest_service("/pkg", ServeDir::new(pkg))
        .nest_service("/bridge", ServeDir::new(site.join("bridge")))
        .nest_service("/fonts", ServeDir::new(site.join("fonts")))
        .route_service("/logo.svg", ServeFile::new(site.join("logo.svg")))
        .route_service("/favicon.png", ServeFile::new(site.join("favicon.png")))
        .with_state(state)
}

async fn server_fn_handler(State(state): State<UiState>, req: Request<Body>) -> Response {
    if !same_origin(req.headers(), &state.trusted) {
        return (
            StatusCode::FORBIDDEN,
            "Cross-origin server function call refused",
        )
            .into_response();
    }
    let backend = state.backend.clone();
    handle_server_fns_with_context(move || provide_context(backend.clone()), req)
        .await
        .into_response()
}

/// CSRF for `/_sf/` (plan §4.3): the generated client can't send `X-XSRF-TOKEN`, so require proof the call came
/// from our own page. `Sec-Fetch-Site` when the browser sends it, else an `Origin` matching `Host` or a trusted
/// origin; requests with neither are refused, since only browsers have any business here.
pub fn same_origin(headers: &HeaderMap, trusted: &[String]) -> bool {
    let get = |name| headers.get(name).and_then(|v| v.to_str().ok());
    if let Some(site) = get("sec-fetch-site") {
        return site == "same-origin";
    }
    let Some(origin) = get(header::ORIGIN.as_str()) else {
        return false;
    };
    if trusted.iter().any(|t| t.trim_end_matches('/') == origin) {
        return true;
    }
    let host = origin.split_once("://").map(|(_, h)| h);
    host.is_some() && host == get(header::HOST.as_str())
}

#[cfg(test)]
mod tests {
    use http::HeaderValue;

    use super::*;

    fn headers(pairs: &[(&'static str, &'static str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.insert(*k, HeaderValue::from_static(v));
        }
        h
    }

    #[test]
    fn sec_fetch_site_decides_when_present() {
        assert!(same_origin(
            &headers(&[("sec-fetch-site", "same-origin")]),
            &[]
        ));
        assert!(!same_origin(
            &headers(&[
                ("sec-fetch-site", "same-site"),
                ("origin", "https://a"),
                ("host", "a")
            ]),
            &[]
        ));
        assert!(!same_origin(
            &headers(&[("sec-fetch-site", "cross-site")]),
            &[]
        ));
    }

    #[test]
    fn origin_must_match_host_or_trusted() {
        assert!(same_origin(
            &headers(&[
                ("origin", "https://tabby.lan:9090"),
                ("host", "tabby.lan:9090")
            ]),
            &[]
        ));
        assert!(!same_origin(
            &headers(&[("origin", "https://evil.example"), ("host", "tabby.lan")]),
            &[]
        ));
        assert!(!same_origin(
            &headers(&[("origin", "null"), ("host", "tabby.lan")]),
            &[]
        ));
        let trusted = ["https://tabby.example.com/".to_owned()];
        assert!(same_origin(
            &headers(&[
                ("origin", "https://tabby.example.com"),
                ("host", "backend:80")
            ]),
            &trusted
        ));
    }

    #[test]
    fn neither_header_is_refused() {
        assert!(!same_origin(&headers(&[("host", "tabby.lan")]), &[]));
    }
}
