//! `/api/1/versions`: the Tabby app this server was built with, as a one-item list (the shape Django served).
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use http::{HeaderValue, header};

use crate::AppState;
use crate::error::ApiResult;

async fn list(State(state): State<AppState>) -> ApiResult<Response> {
    let versions: Vec<_> = state.web.app.iter().collect();
    let mut res = Json(versions).into_response();
    // Django's `cache_page(60)` sent this too
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("max-age=60"));
    Ok(res)
}

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/1/versions", get(list))
}
