//! `/api/1/auth/logout` and `/api/1/auth/logout-everywhere`. Login lives in `social`.
use axum::Router;
use axum::extract::State;
use axum::routing::post;
use http::StatusCode;

use crate::AppState;
use crate::auth::Auth;
use crate::error::{ApiError, ApiResult};
use crate::session::{self, Session};

/// DRF's `Response(None)`: 200 with an empty body, for anonymous and token callers too.
async fn logout(auth: Auth, session: Session) -> ApiResult<StatusCode> {
    if !matches!(auth, Auth::Token(_)) {
        session.flush();
    }
    Ok(StatusCode::OK)
}

/// Ends all of the caller's browser sessions, this one included: whoever holds a stolen cookie is out, and so is
/// the caller, who logs in again. Session auth only; a sync token can't sign its owner out.
async fn logout_everywhere(State(state): State<AppState>, auth: Auth, session: Session) -> ApiResult<StatusCode> {
    let Auth::Session(user) = auth else { return Err(ApiError::not_authenticated()) };
    let ended = session::delete_for_user(&state.db, user.id).await?;
    session.flush();
    tracing::info!(user = user.id, sessions = ended, "logged out everywhere");
    Ok(StatusCode::OK)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/1/auth/logout", post(logout))
        .route("/api/1/auth/logout-everywhere", post(logout_everywhere))
}
