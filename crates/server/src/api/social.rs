//! `/api/1/auth/providers` and the social login: `/api/1/auth/social/{login,complete}/<backend>/`. The callback
//! URLs are registered at every provider, so they never change.
use std::collections::HashMap;

use axum::extract::{Form, Path, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Extension, Json, Router};
use tabby_core::oauth::{self, Backend, LoginError, Pending, ProviderInfo};

use crate::AppState;
use crate::auth::Auth;
use crate::csrf;
use crate::session::Session;
use crate::web;

/// Django's `never_cache`, which social_django puts on both views.
const NEVER_CACHE: &str = "max-age=0, no-cache, no-store, must-revalidate, private";

async fn providers(State(state): State<AppState>) -> Json<Vec<ProviderInfo>> {
    Json(oauth::providers(&state.settings))
}

fn session_key(backend: Backend) -> String {
    format!("oauth:{}", backend.name())
}

/// The first value of a header, as a proxy may append its own.
fn header_first<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name)?.to_str().ok()?.split(',').next().map(str::trim).filter(|v| !v.is_empty())
}

/// The host the browser used: `USE_X_FORWARDED_HOST` and `SECURE_PROXY_SSL_HEADER` as in `settings.py`.
fn request_origin(headers: &HeaderMap) -> (&'static str, String) {
    let scheme = if header_first(headers, "x-forwarded-proto") == Some("https") { "https" } else { "http" };
    let host = header_first(headers, "x-forwarded-host")
        .or_else(|| header_first(headers, header::HOST.as_str()))
        .unwrap_or("localhost");
    (scheme, host.to_owned())
}

fn callback_url(headers: &HeaderMap, backend: Backend) -> String {
    let (scheme, host) = request_origin(headers);
    format!("{scheme}://{host}/api/1/auth/social/complete/{}/", backend.name())
}

fn never_cache(mut res: Response) -> Response {
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static(NEVER_CACHE));
    res
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// A page the browser lands on instead of Django's bare 500. Never echoes provider data.
fn failure(state: &AppState, backend: Backend, err: LoginError) -> Response {
    let status = match &err {
        LoginError::NotConfigured => return web::not_found(),
        LoginError::State | LoginError::Cancelled => StatusCode::BAD_REQUEST,
        LoginError::AlreadyAssociated | LoginError::AmbiguousEmail | LoginError::Inactive => StatusCode::FORBIDDEN,
        LoginError::Provider(_) | LoginError::IdToken(_) => StatusCode::BAD_GATEWAY,
        LoginError::Db(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    if status.is_server_error() {
        tracing::error!(provider = backend.name(), "social login failed: {err}");
    } else {
        tracing::info!(provider = backend.name(), "social login refused: {err}");
    }
    let message = match &err {
        LoginError::Provider(_) | LoginError::IdToken(_) => {
            "The login provider could not be reached or sent an invalid response.".to_owned()
        }
        LoginError::Db(_) => "A server error occurred.".to_owned(),
        other => {
            let mut m = other.to_string();
            m[..1].make_ascii_uppercase();
            format!("{m}.")
        }
    };
    let home = state.settings.login_redirect_url();
    let body = format!(
        "<!doctype html>\n<html lang=\"en\">\n<head><title>Login failed</title></head>\n<body>\n  <h1>Login failed</h1>\n  <p>{}</p>\n  <p><a href=\"{}\">Back to Tabby</a></p>\n</body>\n</html>\n",
        escape(&message),
        escape(&home),
    );
    never_cache((status, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], body).into_response())
}

/// Django's `APPEND_SLASH`: 301 to the same path with `/`, query kept.
async fn append_slash(uri: Uri) -> Response {
    let target = match uri.query() {
        Some(q) => format!("{}/?{q}", uri.path()),
        None => format!("{}/", uri.path()),
    };
    let mut res = web::found(&target);
    *res.status_mut() = StatusCode::MOVED_PERMANENTLY;
    res
}

async fn login(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
    session: Session,
) -> Response {
    // An unconfigured provider 404s; Django redirected to it with `client_id=None`
    let Some(backend) = Backend::from_name(&name).filter(|b| b.is_configured(&state.settings)) else {
        return web::not_found();
    };
    let mut hosts = state.settings.redirect_hosts();
    hosts.push(request_origin(&headers).1);
    let next = query.get("next").and_then(|n| oauth::safe_next(n, &hosts));
    match state.oauth.start(backend, &callback_url(&headers, backend)).await {
        Ok((url, pending)) => {
            session.insert(&session_key(backend), Pending { next, ..pending });
            never_cache(web::found(&url))
        }
        Err(e) => failure(&state, backend, e),
    }
}

async fn complete(
    state: AppState,
    name: String,
    params: HashMap<String, String>,
    headers: HeaderMap,
    session: Session,
    auth: Auth,
) -> Response {
    let Some(backend) = Backend::from_name(&name).filter(|b| b.is_configured(&state.settings)) else {
        return web::not_found();
    };
    // One use: a replayed callback finds nothing
    let pending: Option<Pending> = session.get(&session_key(backend));
    if pending.is_some() {
        session.remove(&session_key(backend));
    }
    let Some(pending) = pending else { return failure(&state, backend, LoginError::State) };
    let identity = match state.oauth.finish(backend, &callback_url(&headers, backend), &params, &pending).await {
        Ok(id) => id,
        Err(e) => return failure(&state, backend, e),
    };
    // A token caller has no session to log into; only a session user is "already logged in"
    let current = match &auth {
        Auth::Session(u) => Some(u.id),
        _ => None,
    };
    let user = match oauth::complete(&state.db, &identity, current).await {
        Ok(u) => u,
        Err(e) => return failure(&state, backend, e),
    };
    let target = pending.next.unwrap_or_else(|| state.settings.login_redirect_url());
    let mut res = web::found(&target);
    if current.is_none() {
        session.login(user.id);
        csrf::rotate(&state.settings, &headers, &mut res);
    }
    never_cache(res)
}

async fn complete_get(
    State(state): State<AppState>,
    Path(name): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    headers: HeaderMap,
    session: Session,
    Extension(auth): Extension<Auth>,
) -> Response {
    complete(state, name, params, headers, session, auth).await
}

/// `response_mode=form_post`. The state check stands in for CSRF, as social_django's `csrf_exempt` did.
async fn complete_post(
    State(state): State<AppState>,
    Path(name): Path<String>,
    headers: HeaderMap,
    session: Session,
    Extension(auth): Extension<Auth>,
    Form(params): Form<HashMap<String, String>>,
) -> Response {
    complete(state, name, params, headers, session, auth).await
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/1/auth/providers", get(providers))
        .route("/api/1/auth/social/login/{backend}", get(append_slash))
        .route("/api/1/auth/social/login/{backend}/", get(login))
        .route("/api/1/auth/social/complete/{backend}", get(append_slash))
        .route("/api/1/auth/social/complete/{backend}/", get(complete_get).post(complete_post))
}
