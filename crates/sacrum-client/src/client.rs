//! GraphQL client for Sacrum API
//!
//! Provides a wrapper around reqwest::Client that handles:
//! - Bearer token authentication (via default headers)
//! - GraphQL query execution with variable support
//! - Automatic response parsing and error extraction
//! - Fragment concatenation for reusable query parts

use crate::config::SacrumConfig;
use crate::error::{GraphqlErrorItem, SacrumClientError, SacrumClientResult};
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use vertebrae_core::{ServiceError, ServiceResult};

/// GraphQL response envelope
#[derive(Debug, Deserialize)]
struct GraphqlResponse<T> {
    data: Option<T>,
    errors: Option<Vec<GraphqlErrorItem>>,
}

fn format_graphql_error(error: &GraphqlErrorItem) -> String {
    let mut message = error.message.clone();

    if let Some(path) = error.path.as_ref().filter(|path| !path.is_empty()) {
        message.push_str(&format!(" (path: {})", path.join(".")));
    }

    if let Some(extensions) = &error.extensions {
        message.push_str(&format!(" (extensions: {})", extensions));
    }

    message
}

/// Reply shape for queries and mutations that return only a record ID.
#[derive(Debug, Deserialize)]
pub(crate) struct IdOnly<I = String> {
    pub(crate) id: I,
}

/// GraphQL request body
#[derive(Serialize)]
struct GraphqlRequest<'a> {
    query: &'a str,
    variables: Value,
}

/// GraphQL client for Sacrum API
///
/// Wraps reqwest::Client and manages authentication and the
/// GraphQL endpoint URL. Bearer auth is set once via default
/// headers in the constructor.
#[derive(Clone)]
pub struct GraphqlClient {
    #[cfg(feature = "test-support")]
    pub(crate) memory: Option<std::sync::Arc<crate::test_support::Memory>>,
    client: Client,
    endpoint: String,
    pub(crate) project_id: String,
    connection_identity: String,
    base_url: String,
    api_token: String,
    /// Replaces the constructor's bearer token on every request when set.
    shared_token: Option<SharedBearerToken>,
    recovery: Option<std::sync::Arc<dyn DaemonCredentialRecovery>>,
}

/// A bearer credential that can be replaced while clients holding it stay alive.
///
/// The daemon renews its access credential in place; every clone observes
/// the replacement on its next request. `Debug` never shows the value.
#[derive(Clone)]
pub struct SharedBearerToken(std::sync::Arc<std::sync::RwLock<String>>);

/// Daemon-owned, single-flight recovery. Implementations persist before publishing
/// credentials and coalesce failures for the same rejected access token.
#[async_trait::async_trait]
pub trait DaemonCredentialRecovery: Send + Sync {
    async fn recover(&self, rejected_access_token: &str) -> SacrumClientResult<()>;
}

impl SharedBearerToken {
    pub fn new(token: impl Into<String>) -> Self {
        Self(std::sync::Arc::new(std::sync::RwLock::new(token.into())))
    }

    pub fn get(&self) -> String {
        self.0
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    pub fn set(&self, token: impl Into<String>) {
        *self
            .0
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = token.into();
    }
}

impl std::fmt::Debug for SharedBearerToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SharedBearerToken(<redacted>)")
    }
}

impl GraphqlClient {
    pub(crate) fn validated_id(id: &str, field: &str) -> ServiceResult<String> {
        uuid::Uuid::parse_str(id)
            .map(|_| id.to_owned())
            .map_err(|e| ServiceError::InvalidInput(format!("invalid {field}: {e}")))
    }

    /// Create a new GraphqlClient from configuration
    ///
    /// Sets the bearer token and content-type as default headers on
    /// the underlying reqwest::Client. Builds the endpoint as
    /// `{base_url}/graphql`.
    pub fn new(config: SacrumConfig) -> Self {
        Self::new_with_daemon_id(config, None)
    }

    /// Create a client authenticated with a daemon access credential.
    ///
    /// Sacrum requires the daemon identity header when the bearer token is a
    /// daemon access credential rather than an account API token.
    pub fn new_with_daemon_id(config: SacrumConfig, daemon_id: Option<&str>) -> Self {
        use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};

        let mut default_headers = HeaderMap::new();
        if let Ok(val) = HeaderValue::from_str(&format!("Bearer {}", config.api_token)) {
            default_headers.insert(AUTHORIZATION, val);
        }
        default_headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
        if let Some(daemon_id) = daemon_id
            && let Ok(value) = HeaderValue::from_str(daemon_id)
        {
            default_headers.insert("x-daemon-id", value);
        }

        let client = Client::builder()
            .default_headers(default_headers)
            .build()
            .unwrap_or_else(|err| {
                log::error!("Failed to build reqwest client with default headers: {err}");
                Client::new()
            });

        let endpoint = format!("{}/graphql", config.base_url);
        let connection_identity = connection_identity(&config.base_url, &config.api_token);

        GraphqlClient {
            #[cfg(feature = "test-support")]
            memory: None,
            client,
            endpoint,
            project_id: config.project_id,
            connection_identity,
            base_url: config.base_url,
            api_token: config.api_token,
            shared_token: None,
            recovery: None,
        }
    }

    /// Create a daemon client whose access credential can be renewed in place.
    ///
    /// `config.api_token` is ignored for authorization; each request reads the
    /// current value of `token`.
    pub fn new_with_daemon_credential(
        config: SacrumConfig,
        daemon_id: &str,
        token: SharedBearerToken,
    ) -> Self {
        let mut client = Self::new_with_daemon_id(config, Some(daemon_id));
        client.shared_token = Some(token);
        client
    }

    pub fn with_daemon_credential_recovery(
        mut self,
        recovery: std::sync::Arc<dyn DaemonCredentialRecovery>,
    ) -> Self {
        self.recovery = Some(recovery);
        self
    }

    /// Send every request over a Unix socket, so concurrency tests do not depend
    /// on free TCP ports. Drops the constructor's default headers; the client
    /// must authenticate with a [`SharedBearerToken`].
    #[cfg(all(unix, feature = "test-support"))]
    pub fn with_unix_socket(mut self, path: &std::path::Path) -> reqwest::Result<Self> {
        self.client = Client::builder().unix_socket(path).build()?;
        Ok(self)
    }

    /// Get the project ID this client is configured for
    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    /// Reuse this authenticated transport for an explicitly addressed project.
    pub fn for_project(&self, project_id: String) -> Self {
        Self {
            project_id,
            ..self.clone()
        }
    }

    /// Stable backend namespace, independent of bearer-token rotation.
    pub fn backend_identity(&self) -> String {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(self.endpoint.as_bytes()))
    }

    pub fn connection_identity(&self) -> &str {
        &self.connection_identity
    }

    /// The base URL and API token of an account client, to open a socket on the
    /// same connection. A daemon's client renews its token, so it has none.
    pub fn account_credential(&self) -> Option<(&str, &str)> {
        self.shared_token
            .is_none()
            .then_some((self.base_url.as_str(), self.api_token.as_str()))
    }

    async fn send_with_recovery(
        &self,
        request_body: &GraphqlRequest<'_>,
    ) -> SacrumClientResult<reqwest::Response> {
        let mut retried = false;
        loop {
            let mut request = self.client.post(&self.endpoint).json(request_body);
            let sent_token = self.shared_token.as_ref().map(SharedBearerToken::get);
            if let Some(token) = &sent_token {
                if token.is_empty() {
                    return Err(SacrumClientError::ApiError {
                        status: 401,
                        message: "daemon re-enrollment required".into(),
                    });
                }
                request = request.bearer_auth(token);
            }
            let response = request.send().await?;
            if response.status() == reqwest::StatusCode::UNAUTHORIZED
                && !retried
                && let (Some(recovery), Some(token)) = (&self.recovery, &sent_token)
            {
                recovery.recover(token).await?;
                retried = true;
                continue;
            }
            return Ok(response);
        }
    }

    async fn send_request<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
        context: &str,
    ) -> SacrumClientResult<GraphqlResponse<T>> {
        let request_body = GraphqlRequest { query, variables };
        let op = extract_operation_name(query);
        let start = std::time::Instant::now();
        log::info!("[GQL] {} {}", op, context);

        let response = self.send_with_recovery(&request_body).await?;
        let status = response.status();
        if !status.is_success() {
            let status_code = status.as_u16();
            let message = response.text().await.unwrap_or_default();
            log::info!(
                "[GQL] {} -> {} ({}ms)",
                op,
                status_code,
                start.elapsed().as_millis()
            );
            return Err(SacrumClientError::ApiError {
                status: status_code,
                message,
            });
        }

        let bytes = response.bytes().await?;
        let gql_response: GraphqlResponse<T> = serde_json::from_slice(&bytes)?;
        log::info!(
            "[GQL] {} -> {} ({}ms)",
            op,
            status.as_u16(),
            start.elapsed().as_millis()
        );

        if let Some(errors) = gql_response.errors.as_ref()
            && !errors.is_empty()
        {
            let messages: Vec<String> = errors.iter().map(format_graphql_error).collect();
            let message = messages.join("; ");
            return Err(SacrumClientError::GraphqlError {
                items: errors.clone(),
                messages,
                message,
            });
        }

        Ok(gql_response)
    }

    /// Execute a GraphQL query and extract a typed field from the response data
    ///
    /// # Arguments
    /// * `query` - The GraphQL query string
    /// * `variables` - Query variables as a serde_json::Value
    /// * `field` - The top-level field name to extract from the `data` object
    ///
    /// # Returns
    /// The deserialized value of `data.{field}`
    pub async fn execute<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
        field: &str,
    ) -> SacrumClientResult<T> {
        let gql_response: GraphqlResponse<Value> = self
            .send_request(query, variables, &format!("(field: {field})"))
            .await?;

        // Extract the requested field from data
        let data = gql_response
            .data
            .ok_or_else(|| SacrumClientError::GraphqlError {
                items: Vec::new(),
                messages: vec!["No data in response".to_string()],
                message: "No data in response".to_string(),
            })?;

        let field_value = data
            .get(field)
            .ok_or_else(|| {
                let msg = format!("Field '{}' not found in response", field);
                SacrumClientError::GraphqlError {
                    items: Vec::new(),
                    messages: vec![msg.clone()],
                    message: msg,
                }
            })?
            .clone();

        let result: T = serde_json::from_value(field_value)?;
        Ok(result)
    }

    /// Execute a GraphQL query and deserialize the full response data object.
    ///
    /// Use this for compound queries with multiple top-level roots, where no
    /// single `data.{field}` should be extracted.
    pub async fn execute_compound<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
    ) -> SacrumClientResult<T> {
        let gql_response: GraphqlResponse<T> =
            self.send_request(query, variables, "(compound)").await?;

        gql_response
            .data
            .ok_or_else(|| SacrumClientError::GraphqlError {
                items: Vec::new(),
                messages: vec!["No data in response".to_string()],
                message: "No data in response".to_string(),
            })
    }

    /// Execute a GraphQL mutation that doesn't need to return data
    ///
    /// Checks for HTTP errors and GraphQL-level errors but doesn't
    /// extract any field from the response data.
    ///
    /// # Arguments
    /// * `query` - The GraphQL query/mutation string
    /// * `variables` - Query variables as a serde_json::Value
    pub async fn execute_void(&self, query: &str, variables: Value) -> SacrumClientResult<()> {
        self.send_request::<Value>(query, variables, "(void)")
            .await?;
        Ok(())
    }
}

/// Concatenate GraphQL fragments before a query string
///
/// Joins all fragment definitions with the main query, separated by newlines.
/// This allows reusing common fragment definitions across multiple queries.
///
/// # Arguments
/// * `query` - The main GraphQL query/mutation string
/// * `fragments` - Slice of fragment definition strings to prepend
///
/// # Returns
/// A single string with all fragments followed by the query
pub fn with_fragments(query: &str, fragments: &[&str]) -> String {
    let mut parts: Vec<&str> = fragments.to_vec();
    parts.push(query);
    parts.join("\n")
}

/// First 8 bytes of `SHA-256(url || 0x00 || token)` in hex; a cache key,
/// not a security boundary — hashing keeps the token unrecoverable.
pub fn connection_identity(base_url: &str, api_token: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(base_url.as_bytes());
    hasher.update([0u8]);
    hasher.update(api_token.as_bytes());
    let digest = hasher.finalize();
    digest[..8]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Extract the operation name from a GraphQL query string.
///
/// Looks for patterns like `query GetTask(...)` or `mutation UpdateTask(...)`.
/// Returns a formatted string like `"query GetTask"` or `"mutation UpdateTask"`.
/// Falls back to `"unknown operation"` if no operation name is found.
fn extract_operation_name(query: &str) -> String {
    for token in ["query", "mutation", "subscription"] {
        if let Some(pos) = query.find(token) {
            let after = &query[pos + token.len()..];
            let name: String = after
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                return format!("{} {}", token, name);
            }
        }
    }
    "unknown operation".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_graphql_client_creation() {
        let config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "test-token".to_string(),
            vertebrae_core::fixture_id("test-project"),
        );
        let client = GraphqlClient::new(config);

        assert_eq!(
            client.project_id(),
            vertebrae_core::fixture_id("test-project")
        );
    }

    #[test]
    fn test_client_endpoint_construction() {
        let config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            vertebrae_core::fixture_id("proj"),
        );
        let client = GraphqlClient::new(config);
        assert_eq!(client.endpoint, "http://localhost:4000/graphql");

        let config2 = SacrumConfig::new(
            "https://api.example.com".to_string(),
            "token".to_string(),
            vertebrae_core::fixture_id("proj"),
        );
        let client2 = GraphqlClient::new(config2);
        assert_eq!(client2.endpoint, "https://api.example.com/graphql");
    }

    #[test]
    fn test_client_project_id_accessor() {
        let config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            "my-special-project".to_string(),
        );
        let client = GraphqlClient::new(config);

        let project_id = client.project_id();
        assert_eq!(project_id, "my-special-project");
        assert_eq!(project_id.len(), 18);
    }

    #[test]
    fn test_client_cloning() {
        let config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "test-token".to_string(),
            vertebrae_core::fixture_id("test-project"),
        );
        let client1 = GraphqlClient::new(config);
        let client2 = client1.clone();

        assert_eq!(client1.project_id(), client2.project_id());
        assert_eq!(client1.endpoint, client2.endpoint);
    }

    #[test]
    fn test_client_preserves_config_values() {
        let config = SacrumConfig::new(
            "http://my-server:5000".to_string(),
            "my-secret-token".to_string(),
            "my-project-id".to_string(),
        );
        let client = GraphqlClient::new(config);

        assert_eq!(client.endpoint, "http://my-server:5000/graphql");
        assert_eq!(client.project_id(), "my-project-id");
    }

    #[test]
    fn test_client_multiple_instances_are_independent() {
        let config1 = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token1".to_string(),
            "project1".to_string(),
        );
        let config2 = SacrumConfig::new(
            "http://localhost:5000".to_string(),
            "token2".to_string(),
            "project2".to_string(),
        );

        let client1 = GraphqlClient::new(config1);
        let client2 = GraphqlClient::new(config2);

        assert_eq!(client1.project_id(), "project1");
        assert_eq!(client2.project_id(), "project2");
        assert_ne!(client1.endpoint, client2.endpoint);
    }

    #[test]
    fn test_client_with_various_base_urls() {
        let urls = vec![
            ("http://localhost:3000", "http://localhost:3000/graphql"),
            ("http://localhost:4000", "http://localhost:4000/graphql"),
            ("http://localhost:5000", "http://localhost:5000/graphql"),
            ("http://api.example.com", "http://api.example.com/graphql"),
            ("https://api.example.com", "https://api.example.com/graphql"),
            (
                "https://staging-api.example.com",
                "https://staging-api.example.com/graphql",
            ),
        ];

        for (base_url, expected_endpoint) in urls {
            let config = SacrumConfig::new(
                base_url.to_string(),
                "token".to_string(),
                vertebrae_core::fixture_id("proj"),
            );
            let client = GraphqlClient::new(config);
            assert_eq!(client.endpoint, expected_endpoint);
        }
    }

    #[test]
    fn test_client_preserves_immutability() {
        let config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "test-token".to_string(),
            vertebrae_core::fixture_id("test-project"),
        );
        let client = GraphqlClient::new(config);

        assert_eq!(
            client.project_id(),
            vertebrae_core::fixture_id("test-project")
        );
        assert_eq!(
            client.project_id(),
            vertebrae_core::fixture_id("test-project")
        );
        assert_eq!(client.endpoint, "http://localhost:4000/graphql");
        assert_eq!(client.endpoint, "http://localhost:4000/graphql");
    }

    #[test]
    fn test_client_clone_creates_independent_copy() {
        let config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "test-token".to_string(),
            vertebrae_core::fixture_id("test-project"),
        );
        let client1 = GraphqlClient::new(config);
        let client2 = client1.clone();

        assert_eq!(client1.project_id(), client2.project_id());
        assert_eq!(client1.endpoint, client2.endpoint);
    }

    #[test]
    fn test_graphql_error_keeps_path_and_extensions_diagnostics() {
        let error = GraphqlErrorItem {
            message: "route_config is invalid".to_string(),
            path: Some(vec![
                "updateWorkflowStep".to_string(),
                "routeConfig".to_string(),
            ]),
            code: None,
            extensions: Some(serde_json::json!({
                "rule": "reference must exist",
                "field_path": "$.rules[0].transition.step_id"
            })),
            field: None,
            fields: None,
            missing: None,
        };

        let formatted = format_graphql_error(&error);
        assert!(formatted.contains("route_config is invalid"));
        assert!(formatted.contains("path: updateWorkflowStep.routeConfig"));
        assert!(formatted.contains("reference must exist"));
        assert!(formatted.contains("$.rules[0].transition.step_id"));
    }

    #[test]
    fn test_client_project_id_with_various_formats() {
        let project_ids = vec![
            "simple",
            "with-dashes",
            "with_underscores",
            "123numeric",
            "MixedCase",
            "very-long-project-id-with-many-segments-and-special-chars",
        ];

        for project_id in project_ids {
            let config = SacrumConfig::new(
                "http://localhost:4000".to_string(),
                "token".to_string(),
                project_id.to_string(),
            );
            let client = GraphqlClient::new(config);
            assert_eq!(client.project_id(), project_id);
        }
    }

    #[test]
    fn test_client_equality_check_with_same_config() {
        let config1 = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            vertebrae_core::fixture_id("proj"),
        );
        let config2 = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            vertebrae_core::fixture_id("proj"),
        );

        let client1 = GraphqlClient::new(config1);
        let client2 = GraphqlClient::new(config2);

        assert_eq!(client1.project_id(), client2.project_id());
        assert_eq!(client1.endpoint, client2.endpoint);
    }

    #[test]
    fn test_client_with_localhost_and_remote_urls() {
        let localhost_config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            vertebrae_core::fixture_id("proj"),
        );
        let remote_config = SacrumConfig::new(
            "https://api.production.example.com".to_string(),
            "token".to_string(),
            vertebrae_core::fixture_id("proj"),
        );

        let localhost_client = GraphqlClient::new(localhost_config);
        let remote_client = GraphqlClient::new(remote_config);

        assert!(localhost_client.endpoint.contains("localhost"));
        assert!(remote_client.endpoint.contains("production"));
        assert_ne!(localhost_client.endpoint, remote_client.endpoint);
    }

    #[test]
    fn test_with_fragments_single() {
        let fragment = "fragment TaskFields on Task { id name }";
        let query = "query { tasks { ...TaskFields } }";
        let result = with_fragments(query, &[fragment]);
        assert!(result.contains(fragment));
        assert!(result.contains(query));
    }

    #[test]
    fn test_with_fragments_multiple() {
        let frag1 = "fragment A on Task { id }";
        let frag2 = "fragment B on Task { name }";
        let query = "query { tasks { ...A ...B } }";
        let result = with_fragments(query, &[frag1, frag2]);
        assert!(result.contains(frag1));
        assert!(result.contains(frag2));
        assert!(result.contains(query));
    }

    #[test]
    fn test_with_fragments_empty() {
        let query = "query { tasks { id } }";
        let result = with_fragments(query, &[]);
        assert_eq!(result, query);
    }

    #[test]
    fn test_project_id_pub_crate_access() {
        let config = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "token".to_string(),
            "direct-access-project".to_string(),
        );
        let client = GraphqlClient::new(config);

        // Verify direct field access works (pub(crate) visibility)
        assert_eq!(client.project_id, "direct-access-project");
    }

    #[test]
    fn test_extract_operation_name_query() {
        let query = r#"query GetTask($id: Uuid4!) { task(id: $id) { id title } }"#;
        assert_eq!(extract_operation_name(query), "query GetTask");
    }

    #[test]
    fn test_extract_operation_name_mutation() {
        let query = r#"mutation UpdateTask($id: Uuid4!, $title: String) { update_task(id: $id, title: $title) { id } }"#;
        assert_eq!(extract_operation_name(query), "mutation UpdateTask");
    }

    #[test]
    fn test_extract_operation_name_with_leading_whitespace() {
        let query = r#"
            mutation CreateTask($title: String!) { create_task(title: $title) { id } }
        "#;
        assert_eq!(extract_operation_name(query), "mutation CreateTask");
    }

    #[test]
    fn test_extract_operation_name_unknown() {
        let query = "{ tasks { id } }";
        assert_eq!(extract_operation_name(query), "unknown operation");
    }

    #[test]
    fn test_connection_identity_is_stable_for_same_backend_and_account() {
        let config1 = SacrumConfig::new(
            "https://vertebrae.dev".to_string(),
            "same-account-token".to_string(),
            "project-a".to_string(),
        );
        let config2 = SacrumConfig::new(
            "https://vertebrae.dev".to_string(),
            "same-account-token".to_string(),
            "project-b".to_string(),
        );
        assert_eq!(
            GraphqlClient::new(config1).connection_identity(),
            GraphqlClient::new(config2).connection_identity()
        );
    }

    #[test]
    fn test_connection_identity_separates_accounts_and_backends() {
        let base = SacrumConfig::new(
            "https://vertebrae.dev".to_string(),
            "account-one-token".to_string(),
            "project".to_string(),
        );
        let other_account = SacrumConfig::new(
            "https://vertebrae.dev".to_string(),
            "account-two-token".to_string(),
            "project".to_string(),
        );
        let other_backend = SacrumConfig::new(
            "http://localhost:4000".to_string(),
            "account-one-token".to_string(),
            "project".to_string(),
        );
        let base_identity = GraphqlClient::new(base).connection_identity().to_string();
        assert_ne!(
            base_identity,
            GraphqlClient::new(other_account).connection_identity()
        );
        assert_ne!(
            base_identity,
            GraphqlClient::new(other_backend).connection_identity()
        );
    }

    #[test]
    fn test_connection_identity_is_a_short_hex_digest_without_the_token() {
        let token = "sac_super_secret_account_token";
        let identity = GraphqlClient::new(SacrumConfig::new(
            "https://vertebrae.dev".into(),
            token.into(),
            "p".into(),
        ))
        .connection_identity()
        .to_string();
        assert_eq!(identity.len(), 16);
        assert!(identity.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(!identity.contains(token));
    }

    #[tokio::test]
    async fn shared_daemon_credential_replacement_applies_to_existing_clients() {
        use wiremock::matchers::{header, method, path};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        for token in ["first-secret", "second-secret"] {
            Mock::given(method("POST"))
                .and(path("/graphql"))
                .and(header("authorization", format!("Bearer {token}").as_str()))
                .and(header("x-daemon-id", "daemon-1"))
                .respond_with(
                    ResponseTemplate::new(200)
                        .set_body_json(serde_json::json!({"data": {"value": token}})),
                )
                .expect(1)
                .mount(&server)
                .await;
        }
        let token = SharedBearerToken::new("first-secret");
        let client = GraphqlClient::new_with_daemon_credential(
            SacrumConfig::new(server.uri(), "first-secret".into(), "proj".into()),
            "daemon-1",
            token.clone(),
        );
        let clone = client.clone();
        let first: String = client
            .execute("query Value { value }", Value::Null, "value")
            .await
            .unwrap();
        token.set("second-secret");
        let second: String = clone
            .execute("query Value { value }", Value::Null, "value")
            .await
            .unwrap();
        assert_eq!(
            (first.as_str(), second.as_str()),
            ("first-secret", "second-secret")
        );
        assert!(!format!("{token:?}").contains("secret"));
    }
    #[tokio::test]
    async fn daemon_401_retries_only_once_even_if_new_access_is_rejected() {
        use wiremock::{Mock, MockServer, ResponseTemplate, matchers::header};
        struct Recovery {
            token: SharedBearerToken,
            calls: std::sync::atomic::AtomicUsize,
        }
        #[async_trait::async_trait]
        impl DaemonCredentialRecovery for Recovery {
            async fn recover(&self, rejected: &str) -> SacrumClientResult<()> {
                assert_eq!(rejected, "old-access");
                self.calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                self.token.set("new-access");
                Ok(())
            }
        }
        let server = MockServer::start().await;
        for access in ["old-access", "new-access"] {
            Mock::given(header("authorization", format!("Bearer {access}").as_str()))
                .respond_with(ResponseTemplate::new(401))
                .expect(1)
                .mount(&server)
                .await;
        }
        let token = SharedBearerToken::new("old-access");
        let recovery = std::sync::Arc::new(Recovery {
            token: token.clone(),
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let client = GraphqlClient::new_with_daemon_credential(
            SacrumConfig::new(server.uri(), String::new(), "project".into()),
            "daemon",
            token,
        )
        .with_daemon_credential_recovery(recovery.clone());
        assert!(matches!(
            client
                .execute_void("query Value { value }", Value::Null)
                .await,
            Err(SacrumClientError::ApiError { status: 401, .. })
        ));
        assert_eq!(recovery.calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
