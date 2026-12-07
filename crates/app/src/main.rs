//! Dev server: the UI over the in-memory fake backend, for `cargo leptos watch` and the look-and-feel capture.
//! Not shipped; the real server mounts `tabby_app::server::router`.
//!
//! `/_dev/as/<anon|user id>` picks who you are (cookie), `/_dev/scenario?versions=0&providers=3` shapes the data.
use std::sync::Arc;

use axum::Router;
use axum::extract::{Path, Query, Request, State};
use axum::middleware::{Next, from_fn};
use axum::response::{IntoResponse, Redirect, Response};
use axum::routing::{get, post};
use http::header;
use leptos::config::get_configuration;
use tabby_app::api::backend::{Backend, Viewer};
use tabby_app::server::{UiOptions, router};
use tower_http::services::ServeFile;

const COOKIE: &str = "tabby_dev_user";

#[derive(serde::Deserialize)]
struct Scenario {
    versions: Option<u8>,
    providers: Option<usize>,
}

#[derive(serde::Deserialize)]
struct Next_ {
    next: Option<String>,
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt().with_env_filter("info").init();
    let conf = get_configuration(None).expect("Cargo.toml [workspace.metadata.leptos]");
    let leptos = conf.leptos_options;
    let addr = leptos.site_addr;
    let site = std::path::PathBuf::from(leptos.site_root.as_ref());
    let backend = Arc::new(Backend::fake());

    let dev = Router::new()
        .route("/_dev/as/{who}", get(login_as))
        .route("/_dev/scenario", get(scenario))
        .route("/api/1/auth/logout", post(logout))
        .route_service("/terminal", ServeFile::new(site.join("terminal.html")))
        .route_service("/demo", ServeFile::new(site.join("demo.html")))
        .with_state(backend.clone());
    let app = dev
        .merge(router::<()>(UiOptions {
            leptos,
            backend,
            trusted_origins: vec![],
        }))
        .layer(from_fn(viewer_from_cookie));

    tracing::info!("dev UI on http://{addr}");
    let listener = tokio::net::TcpListener::bind(addr).await.expect("bind");
    axum::serve(listener, app).await.expect("serve");
}

/// Stands in for the server's session → `Viewer` mapping.
async fn viewer_from_cookie(mut req: Request, next: Next) -> Response {
    let user_id = req
        .headers()
        .get(header::COOKIE)
        .and_then(|v| v.to_str().ok())
        .and_then(|c| {
            c.split(';')
                .find_map(|kv| kv.trim().strip_prefix(&format!("{COOKIE}="))?.parse().ok())
        });
    req.extensions_mut().insert(Viewer { user_id });
    next.run(req).await
}

async fn login_as(Path(who): Path<String>, Query(q): Query<Next_>) -> Response {
    let cookie = match who.parse::<i64>() {
        Ok(id) => format!("{COOKIE}={id}; Path=/; SameSite=Lax"),
        Err(_) => format!("{COOKIE}=; Path=/; Max-Age=0"),
    };
    let to = q
        .next
        .filter(|n| n.starts_with('/') && !n.starts_with("//"))
        .unwrap_or_else(|| "/".into());
    ([(header::SET_COOKIE, cookie)], Redirect::to(&to)).into_response()
}

async fn scenario(State(b): State<Arc<Backend>>, Query(s): Query<Scenario>) -> &'static str {
    b.dev_set_scenario(s.versions.unwrap_or(1) != 0, s.providers.unwrap_or(3));
    "ok"
}

async fn logout() -> Response {
    (
        [(header::SET_COOKIE, format!("{COOKIE}=; Path=/; Max-Age=0"))],
        axum::Json(serde_json::Value::Null),
    )
        .into_response()
}
