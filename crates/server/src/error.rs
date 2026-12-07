use std::collections::BTreeMap;

use axum::Json;
use axum::response::{IntoResponse, Response};
use http::StatusCode;
use serde_json::json;
use tabby_core::CoreError;

/// DRF's error shapes: `{"detail": ...}`, or `{"field": ["message"]}` for validation.
#[derive(Debug)]
pub enum ApiError {
    Detail(StatusCode, String),
    Fields(BTreeMap<String, Vec<String>>),
    Internal(anyhow::Error),
}

impl ApiError {
    pub fn not_authenticated() -> Self {
        ApiError::Detail(StatusCode::FORBIDDEN, "Authentication credentials were not provided.".into())
    }

    pub fn not_found() -> Self {
        ApiError::Detail(StatusCode::NOT_FOUND, "Not found.".into())
    }

    pub fn forbidden(detail: impl Into<String>) -> Self {
        ApiError::Detail(StatusCode::FORBIDDEN, detail.into())
    }

    pub fn bad_request(detail: impl Into<String>) -> Self {
        ApiError::Detail(StatusCode::BAD_REQUEST, detail.into())
    }
}

impl From<CoreError> for ApiError {
    fn from(e: CoreError) -> Self {
        match e {
            CoreError::NotFound => ApiError::not_found(),
            CoreError::Forbidden => ApiError::forbidden("You do not have permission to perform this action."),
            CoreError::Invalid(fields) => ApiError::Fields(fields),
            CoreError::Unavailable(detail) => ApiError::Detail(StatusCode::SERVICE_UNAVAILABLE, detail),
            other => ApiError::Internal(other.into()),
        }
    }
}

impl From<sea_orm::DbErr> for ApiError {
    fn from(e: sea_orm::DbErr) -> Self {
        ApiError::Internal(e.into())
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError::Internal(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::Detail(status, detail) => (status, Json(json!({ "detail": detail }))).into_response(),
            ApiError::Fields(fields) => (StatusCode::BAD_REQUEST, Json(fields)).into_response(),
            ApiError::Internal(e) => {
                tracing::error!("request failed: {e:#}");
                (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "detail": "A server error occurred." })))
                    .into_response()
            }
        }
    }
}

pub type ApiResult<T> = Result<T, ApiError>;
