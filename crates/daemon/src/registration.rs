//! Daemon registration and display-name lookup owned by `vtb-daemon`.

use std::time::Duration;

use serde::{Deserialize, Serialize};
use vertebrae_installer::daemon_control;
use vertebrae_sacrum_client::{DaemonBootstrap, DaemonServiceError, GraphqlClient, SacrumConfig};

use crate::{DaemonEnrollmentClient, DaemonEnrollmentStorage, DaemonIdentity};

/// Summary printed by `vtb-daemon register`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredDaemon {
    pub daemon_id: String,
    pub endpoint: String,
    pub display_name: String,
}

/// Summary printed by `vtb-daemon registered-name`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RegisteredDaemonName {
    pub registered_name: Option<String>,
}

/// Create a daemon record in Sacrum, retrying with numbered suffixes when the
/// machine name is already taken.
pub async fn create_named_daemon(
    client: &GraphqlClient,
    computer: &str,
) -> Result<DaemonBootstrap, DaemonServiceError> {
    let mut names = daemon_control::name_candidates(computer);
    let Some(first) = names.next() else {
        return client.create_daemon(None).await;
    };
    let mut result = client.create_daemon(Some(&first)).await;
    for name in names {
        if !matches!(&result, Err(DaemonServiceError::InvalidName(m)) if m.contains("taken")) {
            break;
        }
        result = client.create_daemon(Some(&name)).await;
    }
    result
}

/// Register and enroll this computer with the configured Sacrum account.
///
/// Cleans up the freshly created daemon record in Sacrum if local token
/// exchange or credential storage fails.
pub async fn register_local_daemon(
    computer: &str,
    replace_existing: bool,
) -> Result<RegisteredDaemon, Box<dyn std::error::Error>> {
    let config = SacrumConfig::load_account()
        .map_err(|error| format!("No backend is configured: {error}"))?;
    let client = GraphqlClient::new(config.clone());
    let bootstrap = create_named_daemon(&client, computer)
        .await
        .map_err(|error| format!("The backend could not register this computer: {error}"))?;
    let daemon_id = bootstrap.daemon.id.clone();
    let display_name = bootstrap.daemon.display_name.clone();

    let enrolled = async {
        let storage = DaemonEnrollmentStorage::begin(&daemon_id, replace_existing)?;
        let result = DaemonEnrollmentClient::new()?
            .exchange(&config.base_url, &daemon_id, &bootstrap.enrollment_token)
            .await?;
        let identity = DaemonIdentity {
            endpoint: config.base_url.clone(),
            daemon_id: result.daemon_id,
            access_token: result.access_token,
            refresh_token: result.refresh_token,
            refresh_token_expires_at: result.refresh_token_expires_at,
            access_token_expires_at: result.access_token_expires_at,
        };
        storage.save(&identity)?;
        Ok::<(), Box<dyn std::error::Error>>(())
    }
    .await;

    if let Err(error) = enrolled {
        if let Err(cleanup) = client.unregister_daemon(&daemon_id).await {
            tracing::warn!(
                daemon_id = %daemon_id,
                error = %cleanup,
                "Could not remove unenrolled daemon"
            );
        }
        return Err(error);
    }

    Ok(RegisteredDaemon {
        daemon_id,
        endpoint: config.base_url,
        display_name,
    })
}

/// Look up the backend-assigned display name for `daemon_id` with a short timeout.
pub async fn lookup_registered_name(config: SacrumConfig, daemon_id: &str) -> Option<String> {
    let client = GraphqlClient::new(config);
    match tokio::time::timeout(Duration::from_secs(2), client.get_daemon(daemon_id)).await {
        Ok(Ok(daemon)) => daemon.map(|d| d.display_name),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{body_string_contains, method};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[tokio::test]
    async fn a_taken_name_falls_back_to_the_next_numbered_name() {
        let server = MockServer::start().await;
        let taken = json!({ "errors": [{
            "message": "name: has already been taken",
            "path": ["createDaemon"],
            "field": "name"
        }]});
        Mock::given(method("POST"))
            .and(body_string_contains(r#""name":"Studio""#))
            .respond_with(ResponseTemplate::new(200).set_body_json(taken))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_string_contains(r#""name":"Studio 2""#))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "createDaemon": {
                    "daemon": {
                        "id": "d-2", "status": "pending", "name": "Studio 2",
                        "display_name": "Studio 2", "inserted_at": "2026-09-05T10:00:00Z",
                        "updated_at": "2026-09-05T10:00:00Z"
                    },
                    "enrollment_token": "one-time",
                    "expires_at": "2026-09-05T12:00:00Z"
                }}
            })))
            .expect(1)
            .mount(&server)
            .await;
        let client = GraphqlClient::new(SacrumConfig::new(
            server.uri(),
            "account".into(),
            "project".into(),
        ));
        let bootstrap = create_named_daemon(&client, " Studio ").await.unwrap();
        assert_eq!(bootstrap.daemon.name.as_deref(), Some("Studio 2"));
        server.verify().await;
    }

    #[tokio::test]
    async fn lookup_registered_name_returns_display_name_and_none_on_error() {
        let server = MockServer::start().await;
        let ok_id = "11111111-1111-4111-8111-111111111111";
        let err_id = "22222222-2222-4222-8222-222222222222";
        Mock::given(method("POST"))
            .and(body_string_contains(ok_id))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "data": { "daemon": {
                    "id": ok_id, "status": "online", "name": "Studio",
                    "display_name": "Studio Mac", "inserted_at": "2026-09-05T10:00:00Z",
                    "updated_at": "2026-09-05T10:00:00Z"
                }}
            })))
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(body_string_contains(err_id))
            .respond_with(ResponseTemplate::new(500))
            .mount(&server)
            .await;

        let config = SacrumConfig::new(server.uri(), "account".into(), "project".into());
        assert_eq!(
            lookup_registered_name(config.clone(), ok_id).await,
            Some("Studio Mac".to_string())
        );
        assert_eq!(lookup_registered_name(config, err_id).await, None);
    }
}
