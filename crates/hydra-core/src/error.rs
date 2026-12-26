/// An error with the HTTP status and stable code clients and the dashboard see.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("{message}")]
pub struct HttpError {
    pub status: u16,
    pub code: String,
    pub message: String,
}

pub type Result<T, E = HttpError> = std::result::Result<T, E>;

pub fn err(status: u16, code: &str, message: impl Into<String>) -> HttpError {
    HttpError {
        status,
        code: code.into(),
        message: message.into(),
    }
}

pub fn internal(e: impl std::fmt::Display) -> HttpError {
    err(500, "internal_error", format!("Internal error: {e}"))
}

impl From<rusqlite::Error> for HttpError {
    fn from(e: rusqlite::Error) -> Self {
        internal(e)
    }
}
