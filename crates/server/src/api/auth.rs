//! `/api/1/auth/logout`. Login lives in `social`.
use axum::Router;
use axum::routing::post;
use http::StatusCode;

use crate::AppState;
use crate::auth::Auth;
use crate::error::ApiResult;
use crate::session::Session;

/// DRF's `Response(None)`: 200 with an empty body, for anonymous and token callers too.
async fn logout(auth: Auth, session: Session) -> ApiResult<StatusCode> {
    if !matches!(auth, Auth::Token(_)) {
        session.flush();
    }
    Ok(StatusCode::OK)
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/1/auth/logout", post(logout))
}
