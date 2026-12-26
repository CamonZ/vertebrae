//! Error types for Sacrum client
//!
//! Defines error types for HTTP communication with the Sacrum API
//! and provides conversion to ServiceError for service layer integration.

use serde::Deserialize;
use thiserror::Error;
use vertebrae_core::error::{HumanInputRejection, ServiceError};

/// Sacrum client result type
pub type SacrumClientResult<T> = Result<T, SacrumClientError>;

/// One structured error item from a GraphQL `errors` array.
///
/// `code` and `extensions` are kept verbatim so callers can classify errors
/// by structured fields instead of parsing formatted message strings.
#[derive(Debug, Clone, Deserialize)]
pub struct GraphqlErrorItem {
    pub message: String,
    pub path: Option<Vec<String>>,
    /// Machine-readable error code Sacrum sets beside `message`.
    #[serde(default)]
    pub code: Option<String>,
    pub extensions: Option<serde_json::Value>,
    /// Changeset field Sacrum sets beside `message`, which it prefixes with `<field>: `.
    #[serde(default)]
    pub field: Option<String>,
    /// Draft keys `unknown_draft_field` rejected.
    #[serde(default)]
    pub fields: Option<Vec<String>>,
    /// Required draft properties `draft_incomplete` reports unset.
    #[serde(default)]
    pub missing: Option<Vec<String>>,
}

/// Prefix Sacrum puts before each `invalid_human_input` violation.
const SCHEMA_VIOLATION_PREFIX: &str = "response does not satisfy the output_schema: ";

/// Classify the gate errors Sacrum returns when an artifact attached to a
/// waiting `human_input` execution, or a draft operation on it, is rejected.
fn human_input_rejection(items: &[GraphqlErrorItem]) -> Option<HumanInputRejection> {
    let with_code = |code: &'static str| {
        items
            .iter()
            .filter(move |item| item.code.as_deref() == Some(code))
    };
    if let Some(item) = with_code("human_input_execution_not_waiting").next() {
        return Some(HumanInputRejection::NotWaiting {
            message: item.message.clone(),
        });
    }
    if let Some(item) = with_code("not_human_input").next() {
        return Some(HumanInputRejection::NotHumanInput {
            message: item.message.clone(),
        });
    }
    if let Some(item) = with_code("human_input_not_draftable").next() {
        return Some(HumanInputRejection::NotDraftable {
            message: item.message.clone(),
        });
    }
    if let Some(item) = with_code("human_input_artifact_not_configured").next() {
        return Some(HumanInputRejection::ArtifactNotConfigured {
            message: item.message.clone(),
        });
    }
    if let Some(item) = with_code("unknown_draft_field").next() {
        return Some(HumanInputRejection::UnknownDraftFields {
            fields: item.fields.clone().unwrap_or_default(),
        });
    }
    if let Some(item) = with_code("draft_incomplete").next() {
        return Some(HumanInputRejection::DraftIncomplete {
            missing: item.missing.clone().unwrap_or_default(),
        });
    }
    if let Some(item) = with_code("invalid_human_input_json").next() {
        let message = item.message.as_str();
        return Some(HumanInputRejection::InvalidJson {
            message: message
                .strip_prefix("artifact body is not valid JSON: ")
                .unwrap_or(message)
                .to_string(),
        });
    }
    let violations: Vec<String> = with_code("invalid_human_input")
        .map(|item| {
            let message = item.message.as_str();
            message
                .strip_prefix(SCHEMA_VIOLATION_PREFIX)
                .unwrap_or(message)
                .to_string()
        })
        .collect();
    (!violations.is_empty()).then_some(HumanInputRejection::SchemaViolations { violations })
}

fn strip_key_prefix_field(message: &str) -> String {
    message
        .strip_prefix("key_prefix: ")
        .or_else(|| message.strip_prefix("keyPrefix: "))
        .unwrap_or(message)
        .to_string()
}

fn extract_quoted_key(message: &str) -> String {
    let Some((_, tail)) = message.split_once('\'') else {
        return String::new();
    };
    tail.split_once('\'')
        .map(|(key, _)| key.to_string())
        .unwrap_or_default()
}

fn classify_key_prefix_message(message: &str, lower: &str) -> ServiceError {
    let clean = strip_key_prefix_field(message);
    if lower.contains("cannot be changed") || lower.contains("immutable") {
        ServiceError::key_prefix_immutable(clean)
    } else {
        ServiceError::invalid_key_prefix(clean)
    }
}

fn classify_key_or_prefix_item(item: &GraphqlErrorItem) -> Option<ServiceError> {
    let code = item.code.as_deref();
    let field = item.field.as_deref();
    let lower = item.message.to_ascii_lowercase();

    if matches!(code, Some("prefix_immutable" | "key_prefix_immutable")) {
        return Some(ServiceError::key_prefix_immutable(strip_key_prefix_field(
            &item.message,
        )));
    }
    if matches!(code, Some("invalid_key_prefix")) {
        return Some(ServiceError::invalid_key_prefix(strip_key_prefix_field(
            &item.message,
        )));
    }
    if matches!(code, Some("invalid_key" | "invalid_task_key")) {
        return Some(ServiceError::invalid_task_key(
            extract_quoted_key(&item.message),
            item.message.clone(),
        ));
    }

    let is_key_prefix_field = matches!(field, Some("key_prefix" | "keyPrefix"))
        || lower.starts_with("key_prefix:")
        || lower.starts_with("keyprefix:");
    if is_key_prefix_field {
        return Some(classify_key_prefix_message(&item.message, &lower));
    }
    if lower.contains("invalid task key") || lower.contains("invalid_key") {
        return Some(ServiceError::invalid_task_key(
            extract_quoted_key(&item.message),
            item.message.clone(),
        ));
    }
    if code == Some("not_found") {
        return Some(ServiceError::TaskNotFound {
            task_id: item.message.clone(),
        });
    }
    None
}

fn classify_key_or_prefix_error(
    items: &[GraphqlErrorItem],
    messages: &[String],
) -> Option<ServiceError> {
    if let Some(error) = items.iter().find_map(classify_key_or_prefix_item) {
        return Some(error);
    }

    let joined = messages.join("; ");
    let lower = joined.to_ascii_lowercase();
    if lower.contains("key_prefix") || lower.contains("keyprefix") {
        return Some(classify_key_prefix_message(&joined, &lower));
    }
    if lower.contains("invalid task key") || lower.contains("invalid_key") {
        return Some(ServiceError::invalid_task_key(
            extract_quoted_key(&joined),
            joined,
        ));
    }
    if lower.contains("not_found") || lower.contains("not found") {
        return Some(ServiceError::TaskNotFound { task_id: joined });
    }
    None
}

/// Errors that can occur when communicating with the Sacrum API
#[derive(Debug, Error)]
pub enum SacrumClientError {
    /// HTTP request failed
    #[error("HTTP request failed: {0}")]
    HttpError(#[from] reqwest::Error),

    /// API returned an error response
    #[error("API error ({status}): {message}")]
    ApiError { status: u16, message: String },

    /// GraphQL error response
    #[error("GraphQL error: {message}")]
    GraphqlError {
        items: Vec<GraphqlErrorItem>,
        messages: Vec<String>,
        message: String,
    },

    /// Configuration error
    #[error("Configuration error: {0}")]
    ConfigError(String),

    /// Serialization/deserialization error
    #[error("Serialization error: {0}")]
    SerializationError(#[from] serde_json::Error),
}

impl From<SacrumClientError> for ServiceError {
    fn from(err: SacrumClientError) -> Self {
        match err {
            SacrumClientError::ApiError {
                status: 404,
                message,
            } => ServiceError::TaskNotFound {
                task_id: format!("API error (404): {message}"),
            },
            SacrumClientError::GraphqlError { items, .. }
                if let Some(rejection) = human_input_rejection(&items) =>
            {
                ServiceError::HumanInputRejected(rejection)
            }
            SacrumClientError::GraphqlError {
                items, messages, ..
            } => classify_key_or_prefix_error(&items, &messages)
                .unwrap_or_else(|| ServiceError::InvalidInput(messages.join("; "))),
            SacrumClientError::HttpError(error) => ServiceError::network_error(error.to_string()),
            SacrumClientError::ApiError { status, message } => {
                ServiceError::api_error(status, message)
            }
            SacrumClientError::ConfigError(message) => ServiceError::config_error(message),
            SacrumClientError::SerializationError(error) => {
                ServiceError::invalid_input(error.to_string())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_api_error_creation() {
        let error = SacrumClientError::ApiError {
            status: 404,
            message: "Not found".to_string(),
        };

        let error_msg = error.to_string();
        assert!(error_msg.contains("404"));
        assert!(error_msg.contains("Not found"));
    }

    #[test]
    fn test_config_error_creation() {
        let error = SacrumClientError::ConfigError("Missing config".to_string());
        assert!(error.to_string().contains("Missing config"));
    }

    #[test]
    fn test_config_error_message() {
        let error = SacrumClientError::ConfigError("Database path not found".to_string());
        assert!(error.to_string().contains("Configuration error"));
    }

    #[test]
    fn test_serialization_error_display() {
        let json_error = serde_json::json!({"key": "value"});
        let error_str = format!("{}", json_error);
        assert!(error_str.contains("key"));
    }

    #[test]
    fn test_api_error_500() {
        let error = SacrumClientError::ApiError {
            status: 500,
            message: "Internal server error".to_string(),
        };

        let msg = error.to_string();
        assert!(msg.contains("500"));
        assert!(msg.contains("Internal server error"));
    }

    #[test]
    fn test_api_error_401() {
        let error = SacrumClientError::ApiError {
            status: 401,
            message: "Unauthorized".to_string(),
        };

        let msg = error.to_string();
        assert!(msg.contains("401"));
        assert!(msg.contains("Unauthorized"));
    }

    #[test]
    fn test_service_error_conversion() {
        let sacrum_error = SacrumClientError::ConfigError("Test error".to_string());
        let service_error: ServiceError = sacrum_error.into();
        let error_msg = service_error.to_string();
        assert!(error_msg.contains("Test error"));
        assert!(matches!(service_error, ServiceError::ConfigError(_)));
    }

    #[test]
    fn test_api_error_conversion_to_service_error() {
        let sacrum_error = SacrumClientError::ApiError {
            status: 429,
            message: "Rate limited".to_string(),
        };
        let service_error: ServiceError = sacrum_error.into();
        let error_msg = service_error.to_string();
        assert!(error_msg.contains("Rate limited"));
        assert!(matches!(
            service_error,
            ServiceError::ApiError { status: 429, .. }
        ));
    }

    #[test]
    fn test_http_error_conversion_to_network_error() {
        let request_error = reqwest::Client::new()
            .get("not a URL")
            .build()
            .expect_err("invalid URL should fail before any request");
        let service_error: ServiceError = SacrumClientError::HttpError(request_error).into();
        assert!(matches!(service_error, ServiceError::NetworkError(_)));
    }

    #[test]
    fn test_graphql_error_creation_and_display() {
        let error = SacrumClientError::GraphqlError {
            items: Vec::new(),
            messages: vec!["field is required".to_string()],
            message: "field is required".to_string(),
        };
        let msg = error.to_string();
        assert!(msg.contains("GraphQL error"));
        assert!(msg.contains("field is required"));
    }

    #[test]
    fn test_graphql_error_retains_structured_items() {
        let error = SacrumClientError::GraphqlError {
            items: vec![GraphqlErrorItem {
                message: "has already been taken".to_string(),
                path: Some(vec!["createDaemon".to_string()]),
                code: None,
                extensions: Some(serde_json::json!({ "field": "name" })),
                field: None,
                fields: None,
                missing: None,
            }],
            messages: vec!["has already been taken".to_string()],
            message: "has already been taken".to_string(),
        };
        let SacrumClientError::GraphqlError { items, .. } = &error else {
            panic!("expected GraphqlError");
        };
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].message, "has already been taken");
        assert_eq!(items[0].path, Some(vec!["createDaemon".to_string()]));
        assert_eq!(
            items[0].extensions,
            Some(serde_json::json!({ "field": "name" }))
        );
    }

    #[test]
    fn test_graphql_error_not_found_converts_to_task_not_found() {
        let error = SacrumClientError::GraphqlError {
            items: Vec::new(),
            messages: vec!["not_found".to_string()],
            message: "not_found".to_string(),
        };
        let service_error: ServiceError = error.into();
        assert!(matches!(service_error, ServiceError::TaskNotFound { .. }));
    }

    #[test]
    fn test_graphql_error_not_found_variant_converts_to_task_not_found() {
        let error = SacrumClientError::GraphqlError {
            items: Vec::new(),
            messages: vec!["Not Found".to_string()],
            message: "Not Found".to_string(),
        };
        let service_error: ServiceError = error.into();
        assert!(matches!(service_error, ServiceError::TaskNotFound { .. }));
    }

    #[test]
    fn test_graphql_error_other_converts_to_invalid_input() {
        let error = SacrumClientError::GraphqlError {
            items: Vec::new(),
            messages: vec!["validation failed".to_string()],
            message: "validation failed".to_string(),
        };
        let service_error: ServiceError = error.into();
        assert!(matches!(service_error, ServiceError::InvalidInput(_)));
        assert!(service_error.to_string().contains("validation failed"));
    }

    fn gate_error(items: &[(&str, &str)]) -> SacrumClientError {
        let items: Vec<GraphqlErrorItem> = items
            .iter()
            .map(|(code, message)| {
                serde_json::from_value(serde_json::json!({"message": message, "code": code}))
                    .unwrap()
            })
            .collect();
        let messages = items.iter().map(|item| item.message.clone()).collect();
        SacrumClientError::GraphqlError {
            items,
            messages,
            message: String::new(),
        }
    }

    #[test]
    fn test_draft_codes_convert_to_rejections_carrying_their_lists() {
        let item = |value: serde_json::Value| -> GraphqlErrorItem {
            serde_json::from_value(value).unwrap()
        };
        let convert = |item: GraphqlErrorItem| -> ServiceError {
            SacrumClientError::GraphqlError {
                messages: vec![item.message.clone()],
                items: vec![item],
                message: String::new(),
            }
            .into()
        };

        let unknown = convert(item(serde_json::json!({
            "message": "not a property of the gate's output_schema: nope",
            "code": "unknown_draft_field",
            "fields": ["nope"]
        })));
        assert!(matches!(
            unknown,
            ServiceError::HumanInputRejected(HumanInputRejection::UnknownDraftFields { ref fields })
                if fields == &["nope".to_string()]
        ));

        let incomplete = convert(item(serde_json::json!({
            "message": "draft is missing required fields: reason",
            "code": "draft_incomplete",
            "missing": ["reason"]
        })));
        assert!(matches!(
            incomplete,
            ServiceError::HumanInputRejected(HumanInputRejection::DraftIncomplete { ref missing })
                if missing == &["reason".to_string()]
        ));

        for (code, expected) in [
            ("human_input_not_draftable", "NotDraftable"),
            (
                "human_input_artifact_not_configured",
                "ArtifactNotConfigured",
            ),
            ("not_human_input", "NotHumanInput"),
        ] {
            let error = convert(item(serde_json::json!({"message": "m", "code": code})));
            let ServiceError::HumanInputRejected(rejection) = error else {
                panic!("{code} should be a human input rejection");
            };
            assert!(format!("{rejection:?}").starts_with(expected), "{code}");
        }

        let violation = convert(item(serde_json::json!({
            "message": "response does not satisfy the output_schema: /approved: Type mismatch.",
            "code": "invalid_human_input"
        })));
        assert!(matches!(
            violation,
            ServiceError::HumanInputRejected(HumanInputRejection::SchemaViolations { ref violations })
                if violations == &["/approved: Type mismatch.".to_string()]
        ));
    }

    #[test]
    fn test_human_input_gate_codes_convert_to_distinct_rejections() {
        let error: ServiceError = gate_error(&[
            (
                "invalid_human_input",
                "response does not satisfy the output_schema: #/approved: Type mismatch.",
            ),
            (
                "invalid_human_input",
                "response does not satisfy the output_schema: #: Required property reason was not present.",
            ),
        ])
        .into();
        let ServiceError::HumanInputRejected(HumanInputRejection::SchemaViolations { violations }) =
            &error
        else {
            panic!("expected schema violations, got {error:?}");
        };
        assert_eq!(
            violations,
            &[
                "#/approved: Type mismatch.",
                "#: Required property reason was not present."
            ]
        );

        let error: ServiceError = gate_error(&[(
            "invalid_human_input_json",
            "artifact body is not valid JSON: unexpected byte at position 0: 0x79 (\"y\")",
        )])
        .into();
        assert!(matches!(
            &error,
            ServiceError::HumanInputRejected(HumanInputRejection::InvalidJson { message })
                if message == "unexpected byte at position 0: 0x79 (\"y\")"
        ));

        let error: ServiceError = gate_error(&[(
            "human_input_execution_not_waiting",
            "step execution is not waiting for human input",
        )])
        .into();
        assert!(matches!(
            &error,
            ServiceError::HumanInputRejected(HumanInputRejection::NotWaiting { message })
                if message == "step execution is not waiting for human input"
        ));

        let error: ServiceError = gate_error(&[("other_code", "something else")]).into();
        assert!(matches!(error, ServiceError::InvalidInput(_)));
    }

    #[test]
    fn test_api_error_404_converts_to_task_not_found() {
        let error = SacrumClientError::ApiError {
            status: 404,
            message: "Resource not found".to_string(),
        };
        let service_error: ServiceError = error.into();
        assert!(matches!(service_error, ServiceError::TaskNotFound { .. }));
    }

    #[test]
    fn test_key_and_prefix_graphql_errors_map_to_distinct_service_errors() {
        let make_error = |value: serde_json::Value| -> ServiceError {
            let item: GraphqlErrorItem = serde_json::from_value(value).unwrap();
            SacrumClientError::GraphqlError {
                messages: vec![item.message.clone()],
                items: vec![item],
                message: String::new(),
            }
            .into()
        };

        let not_found = make_error(serde_json::json!({
            "message": "task with key 'VTB-99' not found",
            "path": ["taskByKey"]
        }));
        assert!(matches!(not_found, ServiceError::TaskNotFound { .. }));

        let invalid_key = make_error(serde_json::json!({
            "message": "invalid task key 'VTB': expected PREFIX-NUMBER such as VTB-1",
            "path": ["taskByKey"]
        }));
        assert!(matches!(
            invalid_key,
            ServiceError::InvalidTaskKey { ref key, ref message }
                if key == "VTB" && message.contains("expected PREFIX-NUMBER")
        ));

        let invalid_prefix = make_error(serde_json::json!({
            "message": "key_prefix: must be 1-10 uppercase letters or digits, starting with a letter",
            "field": "key_prefix",
            "path": ["updateProject"]
        }));
        assert!(matches!(
            invalid_prefix,
            ServiceError::InvalidKeyPrefix { ref message }
                if message == "must be 1-10 uppercase letters or digits, starting with a letter"
        ));

        let immutable_prefix = make_error(serde_json::json!({
            "message": "key_prefix: cannot be changed after task identifiers have been issued",
            "field": "key_prefix",
            "path": ["updateProject"]
        }));
        assert!(matches!(
            immutable_prefix,
            ServiceError::KeyPrefixImmutable { ref message }
                if message == "cannot be changed after task identifiers have been issued"
        ));

        // Short-ID invalid hex prefix should not be misclassified as InvalidKeyPrefix.
        let short_id_prefix = make_error(serde_json::json!({
            "message": "invalid prefix 'xyz': must be 1-8 hexadecimal characters",
            "path": ["resolveShortId"]
        }));
        assert!(matches!(short_id_prefix, ServiceError::InvalidInput(_)));
    }
}
