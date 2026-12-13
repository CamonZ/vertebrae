use std::time::Duration;

use reqwest::StatusCode;
use thiserror::Error;

#[derive(Debug, Error)]
pub(crate) enum TypeSafeError {
    #[error("invalid TypeSafe client configuration: {0}")]
    InvalidConfiguration(String),
    #[error("invalid TypeSafe request: {0}")]
    InvalidRequest(String),
    #[error("TypeSafe request timed out after {timeout:?}")]
    Timeout { timeout: Duration },
    #[error("TypeSafe transport request failed")]
    Transport(#[source] reqwest::Error),
    #[error("TypeSafe response body exceeded the configured limit")]
    ResponseTooLarge,
    #[error("TypeSafe response was malformed: {0}")]
    MalformedResponse(String),
    #[error("TypeSafe API returned HTTP {status}: {message}")]
    ApiError {
        status: u16,
        message: String,
        request_id: String,
    },
    #[error("failed to serialize TypeSafe request")]
    RequestSerialization(#[source] serde_json::Error),
}

impl TypeSafeError {
    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    #[cfg(test)]
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::ApiError { status, .. } => Some(*status),
            _ => None,
        }
    }

    #[expect(
        clippy::wildcard_enum_match_arm,
        reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
    )]
    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::ApiError { request_id, .. } if !request_id.is_empty() => Some(request_id),
            _ => None,
        }
    }
}

pub(crate) fn status_message(status: StatusCode) -> &'static str {
    match status.as_u16() {
        400 | 422 => "request validation failed",
        401 => "authentication failed",
        403 => "access denied",
        404 => "resource not found",
        408 => "request timed out at the service",
        429 => "rate limit exceeded",
        529 => "service overloaded",
        code if (500..=599).contains(&code) => "service error",
        _ => "unexpected HTTP response",
    }
}

pub(crate) fn redacted_decode_error(error: &serde_json::Error) -> String {
    error.to_string().replace('\n', " ")
}
