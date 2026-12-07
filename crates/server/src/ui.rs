//! The Leptos UI (`crates/app`) on the server: SSR pages, `/_sf/` server functions and the built site.
use std::path::PathBuf;
use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use http::Method;
use leptos::config::{Env, LeptosOptions, get_configuration};
use tabby_app::api::backend::Backend;
use tabby_app::server::{UiOptions, Viewer};

use crate::AppState;
use crate::auth::Auth;
use crate::csrf;

/// What cargo-leptos passes in `LEPTOS_*` when it runs the server; otherwise the release layout.
pub fn options() -> LeptosOptions {
    if std::env::var_os("LEPTOS_OUTPUT_NAME").is_some()
        && let Ok(conf) = get_configuration(None)
    {
        return conf.leptos_options;
    }
    let site_root = std::env::var("LEPTOS_SITE_ROOT").unwrap_or_else(|_| "target/site".to_owned());
    LeptosOptions::builder().output_name("tabby-web").site_root(site_root).env(Env::PROD).build()
}

pub fn site_root(options: &LeptosOptions) -> PathBuf {
    PathBuf::from(options.site_root.as_ref())
}

/// Mounted as the server's fallback, so the API and the other server routes always win.
pub fn routes(state: &AppState) -> Router {
    let backend = Backend::new(state.db.clone(), state.settings.clone(), state.storage.clone(), state.versions.clone());
    tabby_app::server::router(UiOptions {
        leptos: state.leptos.clone(),
        backend: Arc::new(backend),
        trusted_origins: state.settings.csrf_trusted_origins(),
        not_found: crate::web::not_found,
    })
    .layer(from_fn_with_state(state.clone(), viewer))
}

/// The UI trusts the session only: a sync token must never drive it or the admin zone (plan §4.3).
async fn viewer(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let user_id = match req.extensions().get::<Auth>() {
        Some(Auth::Session(u)) => Some(u.id),
        _ => None,
    };
    req.extensions_mut().insert(Viewer { user_id });
    let page = req.method() == Method::GET && user_id.is_some();
    let headers = page.then(|| req.headers().clone());
    let mut res = next.run(req).await;
    // Logout is still REST and CSRF-checked: the page must leave the cookie it reads the token from
    if let Some(headers) = headers {
        csrf::ensure(&state.settings, &headers, &mut res);
    }
    res
}
