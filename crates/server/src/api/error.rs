//! The error every endpoint answers with, and what the crates' errors become.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use oort_agent::StoreError;

#[derive(Debug, thiserror::Error)]
pub enum ApiError {
    #[error("not found: {0}")]
    NotFound(String),
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Conflict(String),
    /// A request without (valid) credentials, on endpoints that ask for them.
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    Forbidden(String),
    /// An upstream (LLM provider or MCP server) failed.
    #[error("{0}")]
    BadGateway(String),
    #[error("{0}")]
    Internal(String),
}

impl From<StoreError> for ApiError {
    fn from(e: StoreError) -> Self {
        match e {
            StoreError::NotFound(id) => Self::NotFound(id),
            StoreError::Conflict(m) => Self::Conflict(m),
            other => Self::Internal(other.to_string()),
        }
    }
}

impl From<oort_terminal::TerminalError> for ApiError {
    fn from(e: oort_terminal::TerminalError) -> Self {
        use oort_terminal::TerminalError as E;
        match e {
            E::Conflict(m) => Self::Conflict(m),
            E::Internal(m) => Self::Internal(m),
        }
    }
}

impl From<oort_workbench::WorkbenchError> for ApiError {
    fn from(e: oort_workbench::WorkbenchError) -> Self {
        use oort_workbench::WorkbenchError as E;
        match e {
            E::NotFound(m) => Self::NotFound(m),
            E::BadRequest(m) => Self::BadRequest(m),
            E::Conflict(m) => Self::Conflict(m),
            E::Forbidden(m) => Self::Forbidden(m),
            E::BadGateway(m) => Self::BadGateway(m),
            E::Internal(m) => Self::Internal(m),
        }
    }
}

impl From<oort_stickers::StickerError> for ApiError {
    fn from(e: oort_stickers::StickerError) -> Self {
        use oort_stickers::StickerError as E;
        match e {
            E::NotFound(m) => Self::NotFound(m),
            E::BadRequest(m) => Self::BadRequest(m),
            E::Conflict(m) => Self::Conflict(m),
            E::BadGateway(m) => Self::BadGateway(m),
            E::Internal(m) => Self::Internal(m),
        }
    }
}

impl From<oort_project_docs::DocsError> for ApiError {
    fn from(e: oort_project_docs::DocsError) -> Self {
        use oort_project_docs::DocsError as E;
        match e {
            E::NotFound(m) => Self::NotFound(m),
            E::BadRequest(m) => Self::BadRequest(m),
            E::Conflict(m) => Self::Conflict(m),
            E::Internal(m) => Self::Internal(m),
        }
    }
}

impl From<oort_storage::library::LibraryError> for ApiError {
    fn from(e: oort_storage::library::LibraryError) -> Self {
        use oort_storage::library::LibraryError as E;
        match e {
            E::Invalid(m) => Self::BadRequest(m),
            E::Patch(p) => Self::BadRequest(p.to_string()),
            E::NotFound(m) => Self::NotFound(m),
            E::Conflict(m) => Self::Conflict(m),
            E::Storage(m) => Self::Internal(m),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match self {
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::BadGateway(_) => StatusCode::BAD_GATEWAY,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (
            status,
            Json(serde_json::json!({ "error": self.to_string() })),
        )
            .into_response()
    }
}
