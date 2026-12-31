use std::time::Duration;

use futures::StreamExt;
use serde::Deserialize;
use url::Url;
use uuid::Uuid;

const EXCHANGE_PATH: &str = "/api/daemon/exchange";
/// How long each step of an enrollment may wait for the backend.
pub(crate) const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESPONSE_BODY_BYTES: usize = 16 * 1024;

#[derive(Clone, PartialEq, Eq)]
pub struct EnrollmentResult {
    pub daemon_id: String,
    pub access_token: String,
    pub refresh_token: String,
    pub refresh_token_expires_at: String,
    pub access_token_expires_at: String,
}

impl std::fmt::Debug for EnrollmentResult {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EnrollmentResult")
            .field("daemon_id", &self.daemon_id)
            .field("access_token", &"<redacted>")
            .field("refresh_token", &"<redacted>")
            .field("access_token_expires_at", &"<redacted>")
            .field("refresh_token_expires_at", &"<redacted>")
            .finish()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum EnrollmentError {
    #[error("invalid endpoint: {0}")]
    InvalidEndpoint(String),
    #[error("invalid daemon ID: {0}")]
    InvalidDaemonId(String),
    #[error("bootstrap token is empty")]
    EmptyToken,
    #[error("bootstrap credential was rejected; request a fresh credential from the GUI")]
    InvalidCredentials,
    #[error(
        "the backend refused to enroll daemon {daemon_id} at location {location_id}: the credential was used or has expired, or the daemon or the location is already bound to another; run vtb-daemon register to reuse this location's daemon, or request a fresh credential from the GUI"
    )]
    LocationRefused {
        daemon_id: String,
        location_id: Uuid,
    },
    #[error(
        "the backend does not support enrolling a location; update Sacrum, or enroll without --bind-location"
    )]
    LocationUnsupported,
    #[error("bootstrap exchange request failed: {0}")]
    Transport(String),
    #[error("bootstrap exchange is unavailable; retry when the backend is reachable")]
    Unavailable,
    #[error("bootstrap exchange returned HTTP status {0}")]
    HttpStatus(u16),
    #[error("bootstrap exchange returned an invalid response: {0}")]
    MalformedResponse(String),
}

#[derive(Deserialize)]
struct ExchangeResponse {
    daemon_id: String,
    access_token: String,
    refresh_token: String,
    refresh_token_expires_at: String,
    access_token_expires_at: String,
    #[serde(default)]
    location_id: Option<Uuid>,
}

pub struct DaemonEnrollmentClient {
    client: reqwest::Client,
}

impl Default for DaemonEnrollmentClient {
    fn default() -> Self {
        Self::new().unwrap_or_else(|_| Self {
            client: reqwest::Client::new(),
        })
    }
}

impl DaemonEnrollmentClient {
    pub fn new() -> Result<Self, EnrollmentError> {
        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| EnrollmentError::Transport(error.to_string()))?;
        Ok(Self { client })
    }

    /// Exchange the one-time credential for a token pair. With a `location`,
    /// the backend also binds the daemon to it for good, or refuses.
    pub async fn exchange(
        &self,
        endpoint: &str,
        daemon_id: &str,
        bootstrap_token: &str,
        location: Option<Uuid>,
    ) -> Result<EnrollmentResult, EnrollmentError> {
        let url = exchange_url(endpoint)?;
        validate_daemon_id(daemon_id)?;
        if bootstrap_token.trim().is_empty() {
            return Err(EnrollmentError::EmptyToken);
        }

        let mut request = serde_json::json!({
            "daemon_id": daemon_id,
            "bootstrap_token": bootstrap_token,
        });
        if let Some(location) = location {
            request["location_id"] = serde_json::json!(location);
        }

        let response = self
            .client
            .post(url)
            .json(&request)
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() || error.is_connect() {
                    EnrollmentError::Unavailable
                } else {
                    EnrollmentError::Transport(error.to_string())
                }
            })?;
        check_exchange_status(response.status()).map_err(|error| match (error, location) {
            (EnrollmentError::InvalidCredentials, Some(location_id)) => {
                EnrollmentError::LocationRefused {
                    daemon_id: daemon_id.to_string(),
                    location_id,
                }
            }
            // The request is well formed, so only a backend without locations refuses it.
            (EnrollmentError::HttpStatus(400), Some(_)) => EnrollmentError::LocationUnsupported,
            (error, _) => error,
        })?;
        let body = read_bounded_body(response).await?;
        parse_exchange_response(&body, daemon_id, location)
    }
}

fn check_exchange_status(status: reqwest::StatusCode) -> Result<(), EnrollmentError> {
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(EnrollmentError::InvalidCredentials);
    }
    if status == reqwest::StatusCode::BAD_REQUEST {
        return Err(EnrollmentError::HttpStatus(status.as_u16()));
    }
    if status == reqwest::StatusCode::SERVICE_UNAVAILABLE || status.is_server_error() {
        return Err(EnrollmentError::Unavailable);
    }
    if !status.is_success() {
        return Err(EnrollmentError::HttpStatus(status.as_u16()));
    }
    Ok(())
}

async fn read_bounded_body(response: reqwest::Response) -> Result<Vec<u8>, EnrollmentError> {
    if response
        .content_length()
        .is_some_and(|length| length > MAX_RESPONSE_BODY_BYTES as u64)
    {
        return Err(EnrollmentError::MalformedResponse(
            "response exceeded the 16 KiB limit".to_string(),
        ));
    }
    let mut body = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|error| EnrollmentError::Transport(error.to_string()))?;
        if body.len().saturating_add(chunk.len()) > MAX_RESPONSE_BODY_BYTES {
            return Err(EnrollmentError::MalformedResponse(
                "response exceeded the 16 KiB limit".to_string(),
            ));
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

fn parse_exchange_response(
    body: &[u8],
    daemon_id: &str,
    location: Option<Uuid>,
) -> Result<EnrollmentResult, EnrollmentError> {
    let response: ExchangeResponse = serde_json::from_slice(body)
        .map_err(|_| EnrollmentError::MalformedResponse("invalid token pair JSON".into()))?;
    if response.daemon_id != daemon_id {
        return Err(EnrollmentError::MalformedResponse(
            "response daemon ID did not match the requested identity".to_string(),
        ));
    }
    if location.is_some() && response.location_id != location {
        return Err(EnrollmentError::MalformedResponse(
            "response did not confirm the requested location".to_string(),
        ));
    }
    if [&response.access_token, &response.refresh_token]
        .iter()
        .any(|token| token.is_empty() || token.len() > 512)
    {
        return Err(EnrollmentError::MalformedResponse(
            "response token pair was invalid".to_string(),
        ));
    }
    if [
        &response.access_token_expires_at,
        &response.refresh_token_expires_at,
    ]
    .iter()
    .any(|expiry| chrono::DateTime::parse_from_rfc3339(expiry).is_err())
    {
        return Err(EnrollmentError::MalformedResponse(
            "response expiry was not RFC 3339".to_string(),
        ));
    }

    Ok(EnrollmentResult {
        daemon_id: response.daemon_id,
        access_token: response.access_token,
        refresh_token: response.refresh_token,
        refresh_token_expires_at: response.refresh_token_expires_at,
        access_token_expires_at: response.access_token_expires_at,
    })
}

pub fn validate_daemon_id(daemon_id: &str) -> Result<(), EnrollmentError> {
    uuid::Uuid::parse_str(daemon_id)
        .map(|_| ())
        .map_err(|error| EnrollmentError::InvalidDaemonId(error.to_string()))
}

pub fn exchange_url(endpoint: &str) -> Result<Url, EnrollmentError> {
    let mut url = Url::parse(endpoint)
        .map_err(|error| EnrollmentError::InvalidEndpoint(error.to_string()))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(EnrollmentError::InvalidEndpoint(
            "scheme must be http or https".to_string(),
        ));
    }
    if !crate::phoenix::endpoint_allows_cleartext(&url) {
        return Err(EnrollmentError::InvalidEndpoint(
            "unencrypted endpoints are permitted only for loopback hosts".to_string(),
        ));
    }
    if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(EnrollmentError::InvalidEndpoint(
            "endpoint must include a host and no embedded credentials".to_string(),
        ));
    }
    if url.query().is_some() || url.fragment().is_some() {
        return Err(EnrollmentError::InvalidEndpoint(
            "endpoint must not include a query or fragment".to_string(),
        ));
    }
    let path = url.path().trim_end_matches('/');
    if !path.ends_with(EXCHANGE_PATH) {
        let path = format!("{path}{EXCHANGE_PATH}");
        url.set_path(&path);
    }
    Ok(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAEMON_ID: &str = "33333333-3333-3333-3333-333333333333";

    #[test]
    fn endpoint_validation_preserves_proxy_path_and_rejects_credentials() {
        assert_eq!(
            exchange_url("https://sacrum.example.test/proxy/")
                .unwrap()
                .as_str(),
            "https://sacrum.example.test/proxy/api/daemon/exchange"
        );
        assert!(exchange_url("https://user:secret@sacrum.example.test").is_err());
        assert!(exchange_url("ftp://sacrum.example.test").is_err());
        assert!(exchange_url("http://sacrum.example.test").is_err());
        assert!(exchange_url("http://127.0.0.1:4000").is_ok());
        assert!(exchange_url("https://sacrum.example.test?token=secret").is_err());
    }

    #[test]
    fn daemon_id_validation_requires_uuid() {
        assert!(validate_daemon_id(DAEMON_ID).is_ok());
        assert!(validate_daemon_id("not-a-daemon").is_err());
    }

    #[test]
    fn response_debug_redacts_access_token() {
        let response = EnrollmentResult {
            daemon_id: DAEMON_ID.to_string(),
            access_token: "secret".to_string(),
            refresh_token: "secret".to_string(),
            refresh_token_expires_at: (chrono::Utc::now() + chrono::Duration::days(30))
                .to_rfc3339(),
            access_token_expires_at: "2026-09-07T12:00:00Z".to_string(),
        };
        let debug = format!("{response:?}");
        assert!(!debug.contains("secret"));
        assert!(debug.contains("<redacted>"));
    }
}
