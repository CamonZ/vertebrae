use serde::Deserialize;
use thiserror::Error;
use vertebrae_core::error::{HumanInputRejection, ServiceError};

pub type SacrumClientResult<T> = Result<T, SacrumClientError>;

#[derive(Debug, Clone, Deserialize)]
pub struct GraphqlErrorItem {
    pub message: String,
    pub path: Option<Vec<String>>,
    #[serde(default)]
    pub code: Option<String>,
    pub extensions: Option<serde_json::Value>,
    #[serde(default)]
    pub fields: Option<Vec<String>>,
    #[serde(default)]
    pub missing: Option<Vec<String>>,
}

const SCHEMA_VIOLATION_PREFIX: &str = "response does not satisfy the output_schema: ";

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

#[derive(Debug, Error)]
pub enum SacrumClientError {
    #[error("HTTP request failed: {0}")]
    HttpError(#[from] reqwest::Error),

    #[error("API error ({status}): {message}")]
    ApiError { status: u16, message: String },

    #[error("GraphQL error: {message}")]
    GraphqlError {
        items: Vec<GraphqlErrorItem>,
        messages: Vec<String>,
        message: String,
    },

    #[error("Configuration error: {0}")]
    ConfigError(String),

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
            SacrumClientError::GraphqlError { messages, .. } => {
                let msg = messages.join("; ");
                if msg.contains("not_found") || msg.contains("Not Found") {
                    ServiceError::TaskNotFound { task_id: msg }
                } else {
                    ServiceError::InvalidInput(msg)
                }
            }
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

    fn item(code: Option<&str>, message: &str) -> GraphqlErrorItem {
        GraphqlErrorItem {
            message: message.into(),
            path: None,
            code: code.map(str::to_string),
            extensions: None,
            fields: Some(vec!["extra".into()]),
            missing: Some(vec!["required".into()]),
        }
    }

    #[test]
    fn client_error_to_service_error_mapping_table() {
        assert!(matches!(
            ServiceError::from(SacrumClientError::ApiError {
                status: 404,
                message: "missing".into(),
            }),
            ServiceError::TaskNotFound { .. }
        ));
        assert!(matches!(
            ServiceError::from(SacrumClientError::ApiError {
                status: 500,
                message: "boom".into(),
            }),
            ServiceError::ApiError { status: 500, .. }
        ));
        assert!(matches!(
            ServiceError::from(SacrumClientError::ConfigError("missing token".into())),
            ServiceError::ConfigError(_)
        ));
        assert!(matches!(
            ServiceError::from(SacrumClientError::GraphqlError {
                items: vec![],
                messages: vec!["not_found".into()],
                message: "not_found".into(),
            }),
            ServiceError::TaskNotFound { .. }
        ));
        assert!(matches!(
            ServiceError::from(SacrumClientError::GraphqlError {
                items: vec![],
                messages: vec!["invalid input".into()],
                message: "invalid input".into(),
            }),
            ServiceError::InvalidInput(_)
        ));

        let invalid_json = serde_json::from_str::<serde_json::Value>("{").unwrap_err();
        assert!(matches!(
            ServiceError::from(SacrumClientError::SerializationError(invalid_json)),
            ServiceError::InvalidInput(_)
        ));
    }

    #[test]
    fn human_input_rejection_codes_map_exhaustively() {
        let cases = [
            ("human_input_execution_not_waiting", "not waiting"),
            ("not_human_input", "wrong step"),
            ("human_input_not_draftable", "not draftable"),
            ("human_input_artifact_not_configured", "missing artifact"),
            ("unknown_draft_field", "unknown"),
            ("draft_incomplete", "incomplete"),
            (
                "invalid_human_input_json",
                "artifact body is not valid JSON: eof",
            ),
            (
                "invalid_human_input",
                "response does not satisfy the output_schema: bad type",
            ),
        ];

        for (code, message) in cases {
            let err = SacrumClientError::GraphqlError {
                items: vec![item(Some(code), message)],
                messages: vec![message.into()],
                message: message.into(),
            };
            assert!(
                matches!(ServiceError::from(err), ServiceError::HumanInputRejected(_)),
                "code {code} must map to HumanInputRejected"
            );
        }
    }
}
