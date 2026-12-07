use axum::Router;
use axum::middleware::{from_fn, from_fn_with_state};
use tower_http::trace::TraceLayer;

use crate::AppState;
use crate::{api, auth, security, session, web};

/// Layers run outside in: headers, CORS, session, auth, then the handler.
pub fn build(state: AppState) -> Router {
    Router::new()
        .merge(web::routes(&state))
        .merge(api::routes())
        .fallback(|| async { web::not_found() })
        .layer(from_fn_with_state(state.clone(), auth::layer))
        .layer(from_fn_with_state(state.clone(), session::layer))
        .layer(from_fn_with_state(state.clone(), security::cors))
        .layer(from_fn(security::headers))
        .layer(TraceLayer::new_for_http())
        .with_state(state)
}
