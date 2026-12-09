use reqwest::StatusCode;

use crate::codes::ErrorCode;

/// Result alias for this crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong when calling the API.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The server answered with a non-success status.
    #[error(transparent)]
    Api(#[from] ApiError),

    /// Transport failure (DNS, TLS, timeout, connection reset...).
    ///
    /// For a POST this means the request may or may not have reached the
    /// server. Do not blindly retry: look the order up first (or, for sells,
    /// retry with the same `refer_id`).
    #[error("HTTP transport error: {0}")]
    Http(#[from] reqwest::Error),

    /// A success response whose body did not match the expected shape.
    #[error("could not decode response (HTTP {status}): {source}")]
    Decode {
        status: StatusCode,
        #[source]
        source: serde_json::Error,
        /// Raw body, for logging.
        body: String,
    },

    /// The request was rejected locally before being sent.
    #[error("invalid request: {0}")]
    InvalidRequest(String),

    /// Reading a slip file failed.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// The base URL could not be used.
    #[error("invalid base URL: {0}")]
    InvalidBaseUrl(String),
}

impl Error {
    /// HTTP status, when the server answered.
    pub fn status(&self) -> Option<StatusCode> {
        match self {
            Error::Api(e) => Some(e.status),
            Error::Decode { status, .. } => Some(*status),
            Error::Http(e) => e.status(),
            _ => None,
        }
    }

    /// Machine-readable error code, when the server sent one.
    pub fn code(&self) -> Option<&ErrorCode> {
        match self {
            Error::Api(e) => e.code.as_ref(),
            _ => None,
        }
    }

    /// `true` for HTTP 404 (order not found or not yours).
    pub fn is_not_found(&self) -> bool {
        self.status() == Some(StatusCode::NOT_FOUND)
    }

    /// `true` for HTTP 401 (missing/bad key, or account suspended).
    pub fn is_unauthorized(&self) -> bool {
        self.status() == Some(StatusCode::UNAUTHORIZED)
    }
}

/// An error response from the API: `{ "message": string, "code"?: string }`.
#[derive(Debug, Clone, thiserror::Error)]
#[error("API error (HTTP {status}{}): {message}", code.as_ref().map(|c| format!(", {c}")).unwrap_or_default())]
pub struct ApiError {
    pub status: StatusCode,
    /// Human-readable text (English, sometimes Thai). Do not branch on it.
    pub message: String,
    /// Branch on this instead of `message`. Taken from `code`, or from
    /// `error_code` for slip confirmation errors.
    pub code: Option<ErrorCode>,
    /// The full body (`Value::Null` when it was not JSON).
    pub body: serde_json::Value,
}

impl ApiError {
    pub(crate) fn from_body(status: StatusCode, raw: &[u8]) -> Self {
        let body: serde_json::Value =
            serde_json::from_slice(raw).unwrap_or(serde_json::Value::Null);
        let str_field = |k: &str| body.get(k).and_then(|v| v.as_str()).map(str::to_owned);
        let message = str_field("message")
            .or_else(|| str_field("error_message"))
            .unwrap_or_else(|| {
                let text = String::from_utf8_lossy(raw).trim().to_owned();
                if text.is_empty() {
                    status
                        .canonical_reason()
                        .unwrap_or("unknown error")
                        .to_owned()
                } else {
                    text
                }
            });
        let code = str_field("code")
            .or_else(|| str_field("error_code"))
            .map(ErrorCode::from);
        ApiError {
            status,
            message,
            code,
            body,
        }
    }
}
