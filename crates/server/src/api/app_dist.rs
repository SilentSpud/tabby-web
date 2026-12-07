//! /app-dist/<version>/<path> (storage area). PLACEHOLDER: filled in by its area's branch.
use axum::Router;

use crate::AppState;

pub fn routes() -> Router<AppState> {
    Router::new()
}
