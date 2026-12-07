use std::collections::BTreeMap;

/// Errors the services return; the server maps each to DRF's response shape.
#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("database error: {0}")]
    Db(#[from] sea_orm::DbErr),
    #[error("not found")]
    NotFound,
    #[error("forbidden")]
    Forbidden,
    /// Field errors, DRF's `{"field": ["message"]}`.
    #[error("invalid input")]
    Invalid(BTreeMap<String, Vec<String>>),
    #[error("{0}")]
    Unavailable(String),
    #[error(transparent)]
    Other(#[from] anyhow::Error),
}

impl CoreError {
    pub fn field(field: &str, message: impl Into<String>) -> Self {
        CoreError::Invalid(BTreeMap::from([(field.to_owned(), vec![message.into()])]))
    }
}

pub type CoreResult<T> = Result<T, CoreError>;
