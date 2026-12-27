//! Authentication, constant-time bearer verification, and Origin/CSRF policy
//! for `local-server`.

use std::collections::BTreeSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};

use http::HeaderMap;
use subtle::ConstantTimeEq;
use uuid::Uuid;

/// Default browser origins allowed to talk to `local-server` (Tauri desktop shell).
///
/// Ordinary `http://localhost:*` origins are intentionally excluded in release
/// builds so untrusted local web pages cannot call or probe `local-server`.
pub const DEFAULT_ALLOWED_ORIGINS: &[&str] = &[
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];

/// Environment variable naming the Vite dev server port of the GUI that starts
/// this daemon. Set by `scripts/gui-macos.sh`.
pub const GUI_DEV_PORT_ENV: &str = "GUI_DEV_PORT";

/// Vite dev server port when `GUI_DEV_PORT` is unset or empty.
const DEFAULT_GUI_DEV_PORT: u16 = 1420;

/// Browser origins allowed by default. Debug builds (`tauri dev` and GUI
/// acceptance runs) also allow the one dev server port the GUI runs on.
fn default_allowed_origins(debug_build: bool, gui_dev_port: Option<&str>) -> BTreeSet<String> {
    let mut origins: BTreeSet<String> = DEFAULT_ALLOWED_ORIGINS
        .iter()
        .map(|origin| (*origin).to_string())
        .collect();
    if debug_build {
        let port =
            gui_dev_port
                .filter(|port| !port.is_empty())
                .map_or(DEFAULT_GUI_DEV_PORT, |port| {
                    port.parse().unwrap_or_else(|_| {
                        tracing::warn!(
                            port,
                            "{GUI_DEV_PORT_ENV} is not a port number; using {DEFAULT_GUI_DEV_PORT}"
                        );
                        DEFAULT_GUI_DEV_PORT
                    })
                });
        origins.insert(format!("http://localhost:{port}"));
        origins.insert(format!("http://127.0.0.1:{port}"));
    }
    origins
}

/// Loopback bind & authentication configuration for `local-server`.
#[derive(Debug, Clone)]
pub struct LocalServerConfig {
    bind_addr: SocketAddr,
    bearer_token: String,
    boot_epoch: u64,
    allowed_origins: BTreeSet<String>,
    data_dir: Option<PathBuf>,
    discovery_path: Option<PathBuf>,
}

impl Default for LocalServerConfig {
    fn default() -> Self {
        Self::new()
    }
}

impl LocalServerConfig {
    /// Create a default loopback configuration with an OS-assigned port and a
    /// fresh 256-bit cryptographically random per-boot bearer token.
    pub fn new() -> Self {
        let token = generate_bearer_token();
        let boot_epoch = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_micros() as u64;
        let allowed_origins = default_allowed_origins(
            cfg!(debug_assertions),
            std::env::var(GUI_DEV_PORT_ENV).ok().as_deref(),
        );
        Self {
            bind_addr: SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            bearer_token: token,
            boot_epoch,
            allowed_origins,
            data_dir: None,
            discovery_path: None,
        }
    }

    /// Override the loopback bind address. Non-loopback addresses are rejected.
    pub fn with_bind_addr(mut self, addr: SocketAddr) -> Result<Self, AuthPolicyError> {
        if !addr.ip().is_loopback() {
            return Err(AuthPolicyError::NonLoopbackBind(addr.ip()));
        }
        self.bind_addr = addr;
        Ok(self)
    }

    /// Override the bearer token (primarily for deterministic tests).
    pub fn with_bearer_token(mut self, token: impl Into<String>) -> Result<Self, AuthPolicyError> {
        let token = token.into();
        if token.trim().is_empty() {
            return Err(AuthPolicyError::EmptyToken);
        }
        self.bearer_token = token;
        Ok(self)
    }

    /// Allow an additional exact browser origin.
    pub fn with_allowed_origin(mut self, origin: impl Into<String>) -> Self {
        self.allowed_origins.insert(origin.into());
        self
    }

    /// Write a `0o600` discovery descriptor to `<data_dir>/ipc/local-server.json`.
    pub fn with_data_dir(mut self, data_dir: &Path) -> Self {
        self.data_dir = Some(data_dir.to_path_buf());
        self.discovery_path = Some(resolve_discovery_path(data_dir));
        self
    }

    pub fn data_dir(&self) -> Option<&Path> {
        self.data_dir.as_deref()
    }

    pub fn bind_addr(&self) -> SocketAddr {
        self.bind_addr
    }

    pub fn bearer_token(&self) -> &str {
        &self.bearer_token
    }

    pub fn boot_epoch(&self) -> u64 {
        self.boot_epoch
    }

    pub fn discovery_path(&self) -> Option<&Path> {
        self.discovery_path.as_deref()
    }

    /// Validate the HTTP `Origin` header for CSRF protection.
    ///
    /// - Absent `Origin` is allowed (native desktop shell / CLI clients) and
    ///   still requires a valid bearer token.
    /// - Present `Origin` must exactly match `allowed_origins`.
    pub fn validate_origin(&self, headers: &HeaderMap) -> Result<Option<String>, AuthPolicyError> {
        let Some(raw) = headers.get(http::header::ORIGIN) else {
            return Ok(None);
        };
        let origin = raw
            .to_str()
            .map_err(|_| AuthPolicyError::InvalidOriginHeader)?
            .trim();
        if self.allowed_origins.contains(origin) {
            Ok(Some(origin.to_string()))
        } else {
            Err(AuthPolicyError::DisallowedOrigin(origin.to_string()))
        }
    }

    /// Verify a candidate bearer token in constant time.
    pub fn verify_token(&self, candidate: &str) -> bool {
        let expected = self.bearer_token.as_bytes();
        let provided = candidate.as_bytes();
        expected.len() == provided.len() && bool::from(expected.ct_eq(provided))
    }

    /// Extract and verify `Authorization: Bearer <token>` in constant time.
    pub fn authorize_request(
        &self,
        headers: &HeaderMap,
    ) -> Result<Option<String>, AuthPolicyError> {
        let origin = self.validate_origin(headers)?;
        let Some(raw) = headers.get(http::header::AUTHORIZATION) else {
            return Err(AuthPolicyError::MissingBearerToken);
        };
        let auth = raw
            .to_str()
            .map_err(|_| AuthPolicyError::InvalidBearerToken)?;
        let Some(token) = auth.strip_prefix("Bearer ") else {
            return Err(AuthPolicyError::InvalidBearerToken);
        };
        if self.verify_token(token.trim()) {
            Ok(origin)
        } else {
            Err(AuthPolicyError::InvalidBearerToken)
        }
    }
}

/// Auth & CSRF policy violation errors.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AuthPolicyError {
    #[error("local-server must bind to a loopback address, got {0}")]
    NonLoopbackBind(IpAddr),
    #[error("local-server bearer token must not be empty")]
    EmptyToken,
    #[error("missing Authorization bearer token")]
    MissingBearerToken,
    #[error("invalid Authorization bearer token")]
    InvalidBearerToken,
    #[error("invalid Origin header")]
    InvalidOriginHeader,
    #[error("origin is not allowed: {0}")]
    DisallowedOrigin(String),
}

/// Generate a 256-bit random hex bearer token using OS CSPRNG via `uuid::Uuid::new_v4`.
pub fn generate_bearer_token() -> String {
    format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple())
}

/// Path to the `0o600` discovery descriptor inside `<data_dir>/ipc/`.
pub fn resolve_discovery_path(data_dir: &Path) -> PathBuf {
    data_dir.join("ipc").join("local-server.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn accepts(debug_build: bool, gui_dev_port: Option<&str>, origin: &str) -> bool {
        let config = LocalServerConfig {
            allowed_origins: default_allowed_origins(debug_build, gui_dev_port),
            ..LocalServerConfig::new()
        };
        let mut headers = HeaderMap::new();
        headers.insert(http::header::ORIGIN, origin.parse().expect("valid origin"));
        match config.validate_origin(&headers) {
            Ok(accepted) => {
                assert_eq!(accepted.as_deref(), Some(origin));
                true
            }
            Err(error) => {
                assert_eq!(error, AuthPolicyError::DisallowedOrigin(origin.to_string()));
                false
            }
        }
    }

    #[test]
    fn debug_build_allows_the_default_dev_port_and_rejects_other_localhost_ports() {
        for unset in [None, Some("")] {
            assert!(accepts(true, unset, "http://localhost:1420"));
            assert!(accepts(true, unset, "http://127.0.0.1:1420"));
            assert!(!accepts(true, unset, "http://localhost:1421"));
            assert!(!accepts(true, unset, "http://localhost:8080"));
        }
    }

    #[test]
    fn debug_build_allows_only_the_configured_dev_port() {
        assert!(accepts(true, Some("1421"), "http://localhost:1421"));
        assert!(accepts(true, Some("1421"), "http://127.0.0.1:1421"));
        assert!(accepts(true, Some("1421"), "tauri://localhost"));
        assert!(!accepts(true, Some("1421"), "http://localhost:1420"));
        assert!(!accepts(true, Some("1421"), "http://localhost:8080"));
    }

    #[test]
    fn malformed_dev_port_keeps_the_default() {
        assert!(accepts(true, Some("99999"), "http://localhost:1420"));
        assert!(!accepts(true, Some("99999"), "http://localhost:99999"));
    }

    #[test]
    fn release_build_allows_no_dev_port() {
        for port in [None, Some("1421")] {
            assert!(accepts(false, port, "tauri://localhost"));
            assert!(!accepts(false, port, "http://localhost:1420"));
            assert!(!accepts(false, port, "http://localhost:1421"));
        }
    }
}
