//! `/api/1/user`: the caller's profile. `config_sync_token` is read-only (B5); `active_config` must be the
//! caller's own (B6).
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use bytes::Bytes;
use http::HeaderMap;
use sea_orm::{ColumnTrait, EntityTrait, QueryFilter, QueryOrder};
use serde::Serialize;
use tabby_core::entities::{social_auth, user};
use tabby_core::users::{self, GATEWAY_MAX, ProfileUpdate};

use super::configs::{Fields, parse_body};
use crate::AppState;
use crate::auth::Auth;
use crate::csrf;
use crate::error::{ApiError, ApiResult};

#[derive(Serialize)]
struct UserOut {
    id: i64,
    username: String,
    active_config: Option<i64>,
    custom_connection_gateway: Option<String>,
    custom_connection_gateway_token: Option<String>,
    config_sync_token: String,
    is_pro: bool,
    is_sponsor: bool,
    github_username: Option<String>,
}

struct Sponsorship {
    is_pro: bool,
    is_sponsor: bool,
    github_username: Option<String>,
}

// MERGE: replace with tabby_core::sponsors::check
async fn sponsorship(state: &AppState, user: &user::Model) -> ApiResult<Sponsorship> {
    let github = social_auth::Entity::find()
        .filter(social_auth::Column::UserId.eq(user.id))
        .filter(social_auth::Column::Provider.eq("github"))
        .order_by_asc(social_auth::Column::Id)
        .one(&state.db)
        .await?;
    Ok(Sponsorship {
        is_pro: user.force_pro || state.settings.github_eligible_sponsorships.is_empty(),
        is_sponsor: false,
        github_username: github.and_then(|g| g.extra().get("login").and_then(|v| v.as_str()).map(str::to_owned)),
    })
}

async fn render(state: &AppState, user: user::Model) -> ApiResult<Json<UserOut>> {
    let s = sponsorship(state, &user).await?;
    Ok(Json(UserOut {
        id: user.id,
        username: user.username,
        active_config: user.active_config_id,
        custom_connection_gateway: user.custom_connection_gateway,
        custom_connection_gateway_token: user.custom_connection_gateway_token,
        config_sync_token: user.config_sync_token,
        is_pro: s.is_pro,
        is_sponsor: s.is_sponsor,
        github_username: s.github_username,
    }))
}

/// The view raised `PermissionDenied` itself, hence not DRF's usual "credentials were not provided".
fn denied() -> ApiError {
    ApiError::forbidden("You do not have permission to perform this action.")
}

async fn retrieve(State(state): State<AppState>, auth: Auth, headers: HeaderMap) -> ApiResult<Response> {
    let Some(user) = auth.user().cloned() else { return Err(denied()) };
    let mut res = render(&state, user).await?.into_response();
    // The Angular app reads the CSRF token from this cookie before its first PUT
    if matches!(auth, Auth::Session(_)) {
        csrf::ensure(&state.settings, &headers, &mut res);
    }
    Ok(res)
}

/// Takes the whole object the frontend sends but writes only the three editable fields.
async fn update(
    State(state): State<AppState>,
    auth: Auth,
    headers: HeaderMap,
    body: Bytes,
) -> ApiResult<Json<UserOut>> {
    let Some(user) = auth.user().cloned() else { return Err(denied()) };
    let data = parse_body(&headers, &body)?;
    let mut f = Fields::new(&data);
    let update = ProfileUpdate {
        active_config: f.pk("active_config"),
        custom_connection_gateway: f.char("custom_connection_gateway", GATEWAY_MAX, true, true),
        custom_connection_gateway_token: f.char("custom_connection_gateway_token", GATEWAY_MAX, true, true),
    };
    f.finish()?;
    let user = users::update_profile(&state.db, user, update).await?;
    render(&state, user).await
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/1/user", get(retrieve).put(update))
}
