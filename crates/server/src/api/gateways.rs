//! `POST /api/1/gateways/choose`: anonymous, CSRF-exempt like DRF for anonymous requests.
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};
use tabby_core::gateways;

use crate::AppState;
use crate::error::ApiResult;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/1/gateways/choose", post(choose))
}

async fn choose(State(state): State<AppState>) -> ApiResult<Json<Value>> {
    let chosen = gateways::choose(&state.db, &state.settings.gateway_tls).await?;
    let g = &chosen.gateway;
    Ok(Json(json!({
        "id": g.id,
        "url": chosen.url(),
        "auth_token": chosen.auth_token,
        "host": g.host,
        "port": g.port,
        "admin_port": g.admin_port,
        "enabled": g.enabled,
        "secure": g.secure,
    })))
}
