//! Who a request is: sync token (header, then query) or session, as Django's TokenMiddleware decided.
use axum::extract::{FromRequestParts, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use http::request::Parts;
use http::{Method, header};
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter};
use tabby_core::entities::user;

use crate::AppState;
use crate::csrf;
use crate::error::ApiError;
use crate::session::Session;

#[derive(Clone, Debug)]
pub enum Auth {
    Anonymous,
    /// The desktop app's sync token. Never saves a session or sets a cookie; exempt from CSRF.
    Token(user::Model),
    Session(user::Model),
}

impl Auth {
    pub fn user(&self) -> Option<&user::Model> {
        match self {
            Auth::Anonymous => None,
            Auth::Token(u) | Auth::Session(u) => Some(u),
        }
    }
}

fn token(req: &Request) -> Option<String> {
    let bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            let mut words = v.split_whitespace();
            (words.next() == Some("Bearer")).then(|| words.next()).flatten()
        })
        .map(str::to_owned);
    bearer.or_else(|| {
        url::form_urlencoded::parse(req.uri().query()?.as_bytes())
            .find(|(k, _)| k == "auth_token")
            .map(|(_, v)| v.into_owned())
    })
}

pub async fn layer(State(state): State<AppState>, mut req: Request, next: Next) -> Response {
    let session = req.extensions().get::<Session>().cloned().unwrap_or_default();
    let mut auth = Auth::Anonymous;
    if let Some(t) = token(&req).filter(|t| !t.is_empty()) {
        match user::Entity::find().filter(user::Column::ConfigSyncToken.eq(t)).one(&state.db).await {
            Ok(Some(u)) if u.is_active => auth = Auth::Token(u),
            Ok(_) => {}
            Err(e) => tracing::error!("token lookup failed: {e}"),
        }
    }
    if matches!(auth, Auth::Anonymous)
        && let Some(id) = session.user_id()
    {
        match user::Entity::find_by_id(id).one(&state.db).await {
            Ok(Some(u)) if u.is_active => auth = Auth::Session(u),
            Ok(_) => {}
            Err(e) => tracing::error!("session user lookup failed: {e}"),
        }
    }
    let is_token = matches!(auth, Auth::Token(_));
    if is_token {
        session.disable();
    }
    req.extensions_mut().insert(auth);
    let mut res = next.run(req).await;
    if is_token {
        res.headers_mut().remove(header::SET_COOKIE);
    }
    res
}

fn is_unsafe(method: &Method) -> bool {
    !matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE)
}

/// Resolves the caller and, for a session on an unsafe method, enforces CSRF (DRF did both in `authenticate`).
impl FromRequestParts<AppState> for Auth {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let auth = parts.extensions.get::<Auth>().cloned().unwrap_or(Auth::Anonymous);
        if matches!(auth, Auth::Session(_)) && is_unsafe(&parts.method) {
            csrf::check(parts, &state.settings)?;
        }
        Ok(auth)
    }
}

/// A signed-in caller; anonymous requests get DRF's 403.
pub struct CurrentUser(pub user::Model);

impl FromRequestParts<AppState> for CurrentUser {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        match Auth::from_request_parts(parts, state).await? {
            Auth::Token(u) | Auth::Session(u) => Ok(CurrentUser(u)),
            Auth::Anonymous => Err(ApiError::not_authenticated()),
        }
    }
}

impl FromRequestParts<AppState> for Session {
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &AppState) -> Result<Self, Self::Rejection> {
        Ok(parts.extensions.get::<Session>().cloned().unwrap_or_default())
    }
}
