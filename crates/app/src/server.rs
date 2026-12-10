//! What the server mounts: SSR routes, the `/_sf/` server-function endpoint and the built assets (plan §3.8, §4.5).
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use leptos::prelude::*;
use leptos_axum::{LeptosRoutes, generate_route_list};
use tower::Layer;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::services::fs::ServeFileSystemResponseBody;
use tower_http::services::{ServeDir, ServeFile};
use tower_http::set_header::{SetResponseHeader, SetResponseHeaderLayer};

use crate::api::backend::Backend;
use crate::{App, shell};

pub use crate::api::backend::Viewer;

/// server_fn buffers the whole body without a cap, and anyone can reach `/_sf/`; the UI's calls are tiny.
pub const BODY_LIMIT: usize = 256 * 1024;

/// The CSP nonce the server chose for this request, put in its extensions before the UI runs; the Leptos
/// hydration and resource scripts carry it.
#[derive(Clone, Debug)]
pub struct CspNonce(pub Arc<str>);

/// Everything [`router`] needs from the server.
pub struct UiOptions {
    /// From `leptos::config::get_configuration` (Cargo.toml metadata, overridable with `LEPTOS_*` env vars).
    pub leptos: LeptosOptions,
    pub backend: Arc<Backend>,
    /// Extra origins allowed to call server functions, e.g. `BACKEND_URL` behind a proxy (`scheme://host[:port]`).
    pub trusted_origins: Vec<String>,
    /// For every path the UI doesn't own.
    pub not_found: fn() -> Response,
}

/// `/`, `/app`, `/login`, `/admin/*` (SSR) and `POST /_sf/*` (behind the origin check). The caller must put a
/// [`Viewer`] in each request's extensions, from the session only, before these routes run.
///
/// Not generic over the caller's state on purpose: Leptos' SSR code is then compiled here once, instead of into
/// the server crate, whose debug rlib otherwise passes the 4 GiB archive limit. Mount it as a fallback service.
pub fn router(opts: UiOptions) -> Router {
    let trusted = Arc::new(opts.trusted_origins);
    let backend = opts.backend;
    let leptos = opts.leptos;
    let state = leptos.clone();
    Router::new()
        // Registers every server function's own route as well, with the same context
        .leptos_routes_with_context(
            &state,
            generate_route_list(App),
            move || {
                provide_context(backend.clone());
                let nonce = use_context::<http::request::Parts>().and_then(|p| p.extensions.get::<CspNonce>().cloned());
                if let Some(CspNonce(n)) = nonce {
                    provide_context(leptos::nonce::Nonce::from_value(n));
                }
            },
            move || shell(leptos.clone()),
        )
        .fallback(move || async move { (opts.not_found)() })
        .layer(from_fn_with_state(trusted, guard_server_fns))
        .layer(RequestBodyLimitLayer::new(BODY_LIMIT))
        .with_state(state)
}

/// Hashed Vite output: a changed file gets a new name.
const IMMUTABLE: &str = "public, max-age=31536000, immutable";
/// Stable names whose content changes with a deploy: revalidated (`Last-Modified`) before every reuse.
const REVALIDATE: &str = "no-cache";
/// Stable names whose content doesn't change in practice.
const DAY: &str = "public, max-age=86400";

type Files = Response<ServeFileSystemResponseBody>;

/// Only on files actually served, so a 404 for an asset a deploy hasn't finished copying isn't cached.
fn cached<S>(
    policy: &'static str,
    files: S,
) -> SetResponseHeader<S, impl FnMut(&Files) -> Option<HeaderValue> + Clone> {
    let value = HeaderValue::from_static(policy);
    let make = move |res: &Files| {
        (res.status().is_success() || res.status() == StatusCode::NOT_MODIFIED).then(|| value.clone())
    };
    SetResponseHeaderLayer::overriding(header::CACHE_CONTROL, make).layer(files)
}

/// `.br`/`.gz` siblings, written by `cargo leptos build --precompress`, go to clients that accept them.
fn dir(path: PathBuf) -> ServeDir {
    ServeDir::new(path).precompressed_br().precompressed_gzip()
}

/// The terminal's own policy (the caller's), so `/tabby-app/index.html` opened directly gets what `/terminal` does.
fn terminal_policy<S>(csp: HeaderValue, files: S) -> SetResponseHeader<S, HeaderValue> {
    SetResponseHeaderLayer::overriding(header::CONTENT_SECURITY_POLICY, csp).layer(files)
}

/// The Tabby app (webapp/) under `/tabby-app`, on the main origin or the app's own (`APP_ORIGIN`).
pub fn terminal_assets<S: Clone + Send + Sync + 'static>(leptos: &LeptosOptions, csp: HeaderValue) -> Router<S> {
    let site = PathBuf::from(leptos.site_root.as_ref());
    Router::new()
        .nest_service(
            "/tabby-app/assets",
            terminal_policy(csp.clone(), cached(IMMUTABLE, dir(site.join("tabby-app/assets")))),
        )
        .nest_service("/tabby-app", terminal_policy(csp, cached(REVALIDATE, dir(site.join("tabby-app")))))
}

/// The built site's static files: `/pkg`, `/bridge`, `/fonts`, `/logo.svg` and `/favicon.png` (the Tabby app is
/// [`terminal_assets`]). None of them reads the session, so the caller mounts these outside its session and auth
/// layers.
pub fn assets<S: Clone + Send + Sync + 'static>(leptos: &LeptosOptions) -> Router<S> {
    let site = PathBuf::from(leptos.site_root.as_ref());
    Router::new()
        .nest_service("/pkg", cached(REVALIDATE, dir(site.join(leptos.site_pkg_dir.as_ref()))))
        .nest_service("/bridge", cached(REVALIDATE, dir(site.join("bridge"))))
        .nest_service("/fonts", cached(DAY, ServeDir::new(site.join("fonts"))))
        .route_service("/logo.svg", cached(DAY, ServeFile::new(site.join("logo.svg"))))
        .route_service("/favicon.png", cached(DAY, ServeFile::new(site.join("favicon.png"))))
}

async fn guard_server_fns(State(trusted): State<Arc<Vec<String>>>, req: Request, next: Next) -> Response {
    if req.uri().path().starts_with("/_sf/") && !same_origin(req.headers(), &trusted) {
        return (StatusCode::FORBIDDEN, "Cross-origin server function call refused").into_response();
    }
    next.run(req).await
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
        assert!(same_origin(&headers(&[("sec-fetch-site", "same-origin")]), &[]));
        assert!(!same_origin(
            &headers(&[("sec-fetch-site", "same-site"), ("origin", "https://a"), ("host", "a")]),
            &[]
        ));
        assert!(!same_origin(&headers(&[("sec-fetch-site", "cross-site")]), &[]));
    }

    #[test]
    fn origin_must_match_host_or_trusted() {
        assert!(same_origin(&headers(&[("origin", "https://tabby.lan:9090"), ("host", "tabby.lan:9090")]), &[]));
        assert!(!same_origin(&headers(&[("origin", "https://evil.example"), ("host", "tabby.lan")]), &[]));
        assert!(!same_origin(&headers(&[("origin", "null"), ("host", "tabby.lan")]), &[]));
        let trusted = ["https://tabby.example.com/".to_owned()];
        assert!(same_origin(&headers(&[("origin", "https://tabby.example.com"), ("host", "backend:80")]), &trusted));
    }

    #[test]
    fn neither_header_is_refused() {
        assert!(!same_origin(&headers(&[("host", "tabby.lan")]), &[]));
    }
}
