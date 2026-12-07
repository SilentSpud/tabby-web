//! `/api/1/*`. Each area owns one module and its `routes()`.
use axum::Router;

use crate::AppState;

pub mod app_dist;
pub mod auth;
pub mod configs;
pub mod gateways;
pub mod social;
pub mod user;
pub mod versions;

pub fn routes() -> Router<AppState> {
    Router::new()
        .merge(auth::routes())
        .merge(social::routes())
        .merge(user::routes())
        .merge(configs::routes())
        .merge(versions::routes())
        .merge(app_dist::routes())
        .merge(gateways::routes())
}
