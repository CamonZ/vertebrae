use crate::config::SacrumConfig;
use crate::error::{GraphqlErrorItem, SacrumClientError, SacrumClientResult};
use reqwest::Client;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::time::Instant;
use vertebrae_core::{ServiceError, ServiceResult};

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

fn graphql_protocol_error(message: impl Into<String>) -> SacrumClientError {
    let message = message.into();

    SacrumClientError::GraphqlError {
        items: Vec::new(),
        messages: vec![message.clone()],
        message,
    }
}

#[derive(Debug, Deserialize)]
pub(crate) struct IdOnly<I = String> {
    pub(crate) id: I,
}

#[derive(Default)]
pub(crate) struct Vars(Map<String, Value>);

impl Vars {
    pub(crate) fn new() -> Self {
        Self(Map::new())
    }

    pub(crate) fn set(mut self, key: &str, value: impl Serialize) -> Self {
        self.0.insert(key.to_string(), json!(value));
        self
    }

    pub(crate) fn opt<T: Serialize>(mut self, key: &str, value: Option<T>) -> Self {
        if let Some(value) = value {
            self.0.insert(key.to_string(), json!(value));
        }

        self
    }

    pub(crate) fn non_empty<T: Serialize>(mut self, key: &str, values: &[T]) -> Self {
        if !values.is_empty() {
            self.0.insert(key.to_string(), json!(values));
        }

        self
    }

    pub(crate) fn flag(mut self, key: &str, enabled: bool) -> Self {
        if enabled {
            self.0.insert(key.to_string(), Value::Bool(true));
        }

        self
    }

    pub(crate) fn into_value(self) -> Value {
        Value::Object(self.0)
    }
}

#[derive(Serialize)]
struct GraphqlRequest<'a> {
    query: &'a str,
    variables: Value,
}

#[derive(Clone)]
pub struct GraphqlClient {
    #[cfg(feature = "test-support")]
    pub(crate) memory: Option<std::sync::Arc<crate::test_support::Memory>>,
    client: Client,
    endpoint: String,
    pub(crate) project_id: String,
    connection_identity: String,
    shared_token: Option<SharedBearerToken>,
    recovery: Option<std::sync::Arc<dyn DaemonCredentialRecovery>>,
}

#[derive(Clone)]
pub struct SharedBearerToken(std::sync::Arc<std::sync::RwLock<String>>);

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

    pub(crate) fn active_project_id(&self) -> ServiceResult<String> {
        Self::validated_id(self.project_id(), "active project id")
    }

    pub(crate) fn json_variable(value: &impl Serialize, label: &str) -> ServiceResult<String> {
        serde_json::to_string(value)
            .map_err(|e| ServiceError::validation_failed(format!("Invalid {label}: {e}")))
    }

    pub fn new(config: SacrumConfig) -> Self {
        Self::new_with_daemon_id(config, None)
    }

    pub fn new_with_daemon_id(config: SacrumConfig, daemon_id: Option<&str>) -> Self {
        let default_headers = build_default_headers(&config.api_token, daemon_id);
        let client = Client::builder()
            .default_headers(default_headers)
            .build()
            .unwrap_or_else(|_| Client::new());

        let endpoint = format!("{}/graphql", config.base_url);
        let connection_identity = connection_identity(&config.base_url, &config.api_token);

        GraphqlClient {
            #[cfg(feature = "test-support")]
            memory: None,
            client,
            endpoint,
            project_id: config.project_id,
            connection_identity,
            shared_token: None,
            recovery: None,
        }
    }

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

    pub fn project_id(&self) -> &str {
        &self.project_id
    }

    pub fn for_project(&self, project_id: String) -> Self {
        Self {
            project_id,
            ..self.clone()
        }
    }

    pub fn backend_identity(&self) -> String {
        use sha2::{Digest, Sha256};

        format!("{:x}", Sha256::digest(self.endpoint.as_bytes()))
    }

    pub fn connection_identity(&self) -> &str {
        &self.connection_identity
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
        let start = Instant::now();

        log::info!("[GQL] {} {}", op, context);

        let response = self.send_with_recovery(&request_body).await?;
        parse_graphql_response(response, &op, start).await
    }

    pub async fn execute<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
        field: &str,
    ) -> SacrumClientResult<T> {
        let gql_response: GraphqlResponse<Value> = self
            .send_request(query, variables, &format!("(field: {field})"))
            .await?;

        let data = gql_response
            .data
            .ok_or_else(|| graphql_protocol_error("No data in response"))?;

        let field_value = data
            .get(field)
            .ok_or_else(|| {
                graphql_protocol_error(format!("Field '{field}' not found in response"))
            })?
            .clone();

        Ok(serde_json::from_value(field_value)?)
    }

    pub(crate) async fn execute_with_fragments<T: DeserializeOwned>(
        &self,
        query: &str,
        fragments: &[&str],
        variables: Value,
        field: &str,
    ) -> SacrumClientResult<T> {
        let full_query = with_fragments(query, fragments);
        self.execute(&full_query, variables, field).await
    }

    pub(crate) async fn execute_compound_with_fragments<T: DeserializeOwned>(
        &self,
        query: &str,
        fragments: &[&str],
        variables: Value,
    ) -> SacrumClientResult<T> {
        let full_query = with_fragments(query, fragments);
        self.execute_compound(&full_query, variables).await
    }

    pub(crate) async fn execute_id<I: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
        field: &str,
    ) -> SacrumClientResult<I> {
        let response: IdOnly<I> = self.execute(query, variables, field).await?;
        Ok(response.id)
    }

    pub async fn execute_compound<T: DeserializeOwned>(
        &self,
        query: &str,
        variables: Value,
    ) -> SacrumClientResult<T> {
        let gql_response: GraphqlResponse<T> =
            self.send_request(query, variables, "(compound)").await?;

        gql_response
            .data
            .ok_or_else(|| graphql_protocol_error("No data in response"))
    }

    pub async fn execute_void(&self, query: &str, variables: Value) -> SacrumClientResult<()> {
        self.send_request::<Value>(query, variables, "(void)")
            .await?;

        Ok(())
    }

    pub(crate) async fn void_op(&self, query: &str, variables: Value) -> ServiceResult<()> {
        Ok(self.execute_void(query, variables).await?)
    }
}

fn build_default_headers(api_token: &str, daemon_id: Option<&str>) -> reqwest::header::HeaderMap {
    use reqwest::header::{AUTHORIZATION, CONTENT_TYPE, HeaderMap, HeaderValue};

    let mut headers = HeaderMap::new();

    if let Ok(val) = HeaderValue::from_str(&format!("Bearer {api_token}")) {
        headers.insert(AUTHORIZATION, val);
    }

    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));

    if let Some(daemon_id) = daemon_id
        && let Ok(value) = HeaderValue::from_str(daemon_id)
    {
        headers.insert("x-daemon-id", value);
    }

    headers
}

async fn parse_graphql_response<T: DeserializeOwned>(
    response: reqwest::Response,
    op: &str,
    start: Instant,
) -> SacrumClientResult<GraphqlResponse<T>> {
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

pub fn with_fragments(query: &str, fragments: &[&str]) -> String {
    let mut parts: Vec<&str> = fragments.to_vec();
    parts.push(query);
    parts.join("\n")
}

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
                return format!("{token} {name}");
            }
        }
    }

    "unknown operation".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    proptest! {
        #[test]
        fn connection_identity_is_deterministic_hex_and_boundary_safe(
            base_url in "https?://[a-z0-9.-]{1,20}",
            token in "[a-zA-Z0-9_-]{8,32}",
            split_a in "[a-z]{1,8}",
            split_b in "[a-z]{1,8}",
        ) {
            let id = connection_identity(&base_url, &token);
            prop_assert_eq!(id.len(), 16);
            prop_assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
            prop_assert!(!id.contains(&token));
            prop_assert_eq!(id, connection_identity(&base_url, &token));

            let combined = format!("{split_a}{split_b}");
            prop_assert_ne!(
                connection_identity(&split_a, &split_b),
                connection_identity(&combined, "")
            );
        }

        #[test]
        fn client_endpoint_and_identity_properties(
            base_url in "https?://[a-z0-9.-]{1,16}(:[0-9]{2,5})?",
            token in "[a-zA-Z0-9_-]{4,16}",
            project_a in "[a-z0-9_-]{1,16}",
            project_b in "[a-z0-9_-]{1,16}",
        ) {
            let client_a = GraphqlClient::new(SacrumConfig::new(
                base_url.clone(),
                token,
                project_a.clone(),
            ));
            let client_b = client_a.for_project(project_b.clone());

            prop_assert_eq!(&client_a.endpoint, &format!("{base_url}/graphql"));
            prop_assert_eq!(client_a.project_id(), project_a.as_str());
            prop_assert_eq!(client_b.project_id(), project_b.as_str());
            prop_assert_eq!(client_a.connection_identity(), client_b.connection_identity());
            prop_assert_eq!(client_a.backend_identity(), client_b.backend_identity());
        }

        #[test]
        fn extract_operation_name_matches_keyword_and_ident(
            kind in prop_oneof![Just("query"), Just("mutation"), Just("subscription")],
            op_name in "[A-Za-z][A-Za-z0-9_]{0,20}",
            padding in "[ \n\t]{0,4}",
        ) {
            let query = format!("{padding}{kind} {op_name}($id: Uuid4!) {{ id }}");
            prop_assert_eq!(extract_operation_name(&query), format!("{kind} {op_name}"));
        }
    }

    #[test]
    fn with_fragments_and_error_formatting_contracts() {
        assert_eq!(with_fragments("query { id }", &[]), "query { id }");
        assert_eq!(
            with_fragments("query { ...A ...B }", &["fragment A", "fragment B"]),
            "fragment A\nfragment B\nquery { ...A ...B }"
        );
        assert_eq!(
            extract_operation_name("{ tasks { id } }"),
            "unknown operation"
        );

        let error = GraphqlErrorItem {
            message: "route_config is invalid".to_string(),
            path: Some(vec!["updateWorkflowStep".into(), "routeConfig".into()]),
            code: None,
            extensions: Some(json!({ "rule": "reference must exist" })),
            fields: None,
            missing: None,
        };
        let formatted = format_graphql_error(&error);
        assert!(formatted.contains("route_config is invalid"));
        assert!(formatted.contains("path: updateWorkflowStep.routeConfig"));
        assert!(formatted.contains("reference must exist"));
    }

    #[tokio::test]
    async fn shared_daemon_credential_replacement_applies_to_existing_clients() {
        let server = MockServer::start().await;

        for token in ["first-secret", "second-secret"] {
            Mock::given(method("POST"))
                .and(path("/graphql"))
                .and(header("authorization", format!("Bearer {token}").as_str()))
                .and(header("x-daemon-id", "daemon-1"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(json!({"data": {"value": token}})),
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
