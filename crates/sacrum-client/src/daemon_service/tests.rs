use super::*;
use crate::client::GraphqlClient;
use crate::config::SacrumConfig;
use crate::error::{GraphqlErrorItem, SacrumClientError};
use crate::test_harness::MockGql;
use serde_json::{Value, json};

const DAEMON_ID: &str = "33333333-3333-4333-8333-333333333333";

fn daemon_json(status: &str, name: Option<&str>) -> Value {
    json!({
        "id": DAEMON_ID,
        "name": name,
        "display_name": name.unwrap_or("33333333"),
        "status": status,
        "hostname": "builder-1",
        "os": "macos",
        "arch": "aarch64",
        "daemon_version": "0.1.0",
        "max_concurrency": 4,
        "active_slots": 1,
        "connected": true,
        "enrolled_at": "2026-12-01T10:00:00Z",
        "last_seen_at": "2026-12-01T10:05:00Z",
        "revoked_at": null,
        "unregistered_at": null,
    })
}

fn graphql_item(
    message: &str,
    path: Option<Vec<&str>>,
    extensions: Option<Value>,
) -> GraphqlErrorItem {
    GraphqlErrorItem {
        message: message.to_string(),
        path: path.map(|p| p.into_iter().map(str::to_string).collect()),
        code: None,
        extensions,
        fields: None,
        missing: None,
    }
}

#[test]
fn daemon_status_round_trips_known_and_unknown_values() {
    for (wire, expected) in [
        ("pending", DaemonStatus::Pending),
        ("active", DaemonStatus::Active),
        ("revoked", DaemonStatus::Revoked),
        ("removed", DaemonStatus::Removed),
        ("future_state", DaemonStatus::Unknown("future_state".into())),
    ] {
        let decoded: DaemonStatus = serde_json::from_value(json!(wire)).unwrap();
        assert_eq!(decoded, expected);
        assert_eq!(serde_json::to_value(&decoded).unwrap(), json!(wire));
    }
}

#[tokio::test]
async fn fleet_reads_and_input_validation_contracts() {
    let gql = MockGql::start().await;

    assert!(matches!(
        gql.client().get_daemon("not-a-uuid").await,
        Err(DaemonServiceError::InvalidInput {
            field: "daemon id",
            ..
        })
    ));
    assert!(matches!(
        gql.client().set_max_concurrency(DAEMON_ID, 0).await,
        Err(DaemonServiceError::InvalidInput {
            field: "max concurrency",
            ..
        })
    ));
    assert!(gql.requests().await.is_empty());

    gql.mock_ok(
        "ListDaemonFleet",
        "daemons",
        json!([daemon_json("future_state", Some("mac"))]),
    )
    .await;
    let fleet = gql.client().list_fleet().await.unwrap();
    assert_eq!(fleet.len(), 1);
    assert_eq!(
        fleet[0].status,
        DaemonStatus::Unknown("future_state".into())
    );

    gql.mock_ok("GetDaemon(", "daemon", Value::Null).await;
    assert!(gql.client().get_daemon(DAEMON_ID).await.unwrap().is_none());

    gql.mock_ok(
        "GetDaemonEnrollmentMetadata",
        "daemonEnrollmentMetadata",
        json!({
            "daemon_id": DAEMON_ID,
            "status": "active",
            "credentials": [{
                "id": "44444444-4444-4444-8444-444444444444",
                "credential_kind": "bootstrap",
                "status": "active",
                "issued_at": "2026-12-01T10:00:00Z",
                "expires_at": "2026-12-02T10:00:00Z",
                "used_at": null,
                "revoked_at": null,
            }]
        }),
    )
    .await;
    let meta = gql
        .client()
        .get_enrollment_metadata(DAEMON_ID)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(meta.credentials.len(), 1);
}

#[tokio::test]
async fn daemon_mutations_and_rename_tri_state_contracts() {
    let gql = MockGql::start().await;
    let bootstrap = json!({
        "daemon": daemon_json("pending", Some("mac")),
        "enrollment_token": "secret-bootstrap",
        "expires_at": "2026-12-02T10:00:00Z",
    });

    gql.mock_ok_table(&[
        ("CreateDaemon", "createDaemon", bootstrap.clone()),
        (
            "RotateDaemonCredentials",
            "rotateDaemonCredentials",
            bootstrap,
        ),
        (
            "RenameDaemon",
            "renameDaemon",
            daemon_json("active", Some("new")),
        ),
        (
            "SetDaemonMaxConcurrency",
            "setDaemonMaxConcurrency",
            daemon_json("active", Some("mac")),
        ),
        (
            "ClearDaemonMaxConcurrency",
            "clearDaemonMaxConcurrency",
            daemon_json("active", Some("mac")),
        ),
        ("RevokeDaemon", "revokeDaemon", daemon_json("revoked", None)),
        (
            "UnregisterDaemon",
            "unregisterDaemon",
            daemon_json("removed", None),
        ),
    ])
    .await;

    let c = gql.client();
    c.create_daemon(None).await.unwrap();
    c.create_daemon(Some("mac")).await.unwrap();
    c.rename_daemon(DAEMON_ID, DaemonRename::Unchanged)
        .await
        .unwrap();
    c.rename_daemon(DAEMON_ID, DaemonRename::Clear)
        .await
        .unwrap();
    c.rename_daemon(DAEMON_ID, DaemonRename::Set("new".into()))
        .await
        .unwrap();
    c.set_max_concurrency(DAEMON_ID, 4).await.unwrap();
    c.clear_max_concurrency(DAEMON_ID).await.unwrap();
    c.revoke_daemon(DAEMON_ID).await.unwrap();
    c.unregister_daemon(DAEMON_ID).await.unwrap();
    c.rotate_credentials(DAEMON_ID).await.unwrap();

    let reqs = gql.requests().await;
    assert!(reqs[0]["variables"].get("name").is_none());
    assert_eq!(reqs[1]["variables"]["name"], json!("mac"));
    assert!(reqs[2]["variables"].get("name").is_none());
    assert_eq!(reqs[3]["variables"]["name"], Value::Null);
    assert_eq!(reqs[4]["variables"]["name"], json!("new"));
}

#[test]
fn refusal_and_name_error_classification_matrix() {
    for (code, expected) in [
        ("not_found", DaemonRefusal::NotFound),
        ("terminal_state", DaemonRefusal::TerminalState),
        ("active_session", DaemonRefusal::ActiveSession),
        ("ownership_unknown", DaemonRefusal::OwnershipUnknown),
    ] {
        let err = SacrumClientError::GraphqlError {
            items: vec![graphql_item(
                "localized",
                Some(vec!["op"]),
                Some(json!({ "code": code })),
            )],
            messages: vec!["localized".into()],
            message: "localized".into(),
        };
        assert!(matches!(
            map_client_error(err, DaemonTransport::Write),
            DaemonServiceError::Refused(r) if r == expected
        ));
    }

    let name_err = SacrumClientError::GraphqlError {
        items: vec![graphql_item(
            "taken",
            Some(vec!["renameDaemon"]),
            Some(json!({ "field": "name" })),
        )],
        messages: vec!["taken".into()],
        message: "taken".into(),
    };
    assert!(matches!(
        map_client_error(name_err, DaemonTransport::Write),
        DaemonServiceError::InvalidName(m) if m == "taken"
    ));
}

#[tokio::test]
async fn transport_and_malformed_response_classification_matrix() {
    let unreachable = GraphqlClient::new(SacrumConfig::new(
        "http://127.0.0.1:1".into(),
        "t".into(),
        "p".into(),
    ));
    assert!(matches!(
        unreachable.create_daemon(None).await,
        Err(DaemonServiceError::Unavailable(_))
    ));

    let gql_502 = MockGql::start().await;
    gql_502
        .mock_status("CreateDaemon", 502, "bad gateway")
        .await;
    gql_502
        .mock_status("ListDaemonFleet", 502, "bad gateway")
        .await;
    assert!(matches!(
        gql_502.client().create_daemon(None).await,
        Err(DaemonServiceError::AmbiguousTransport(_))
    ));
    assert!(matches!(
        gql_502.client().list_fleet().await,
        Err(DaemonServiceError::Unavailable(_))
    ));

    let gql_null = MockGql::start().await;
    gql_null
        .mock_raw("CreateDaemon", json!({ "data": null }))
        .await;
    gql_null
        .mock_raw("ListDaemonFleet", json!({ "data": null }))
        .await;
    assert!(matches!(
        gql_null.client().create_daemon(None).await,
        Err(DaemonServiceError::AmbiguousTransport(_))
    ));
    assert!(matches!(
        gql_null.client().list_fleet().await,
        Err(DaemonServiceError::MalformedResponse(_))
    ));

    let gql_401 = MockGql::start().await;
    gql_401
        .mock_status("ListDaemonFleet", 401, "unauthorized")
        .await;
    assert!(matches!(
        gql_401.client().list_fleet().await,
        Err(DaemonServiceError::Unavailable(_))
    ));

    let gql_ts = MockGql::start().await;
    let mut bad = daemon_json("active", None);
    bad["enrolled_at"] = json!("not-a-timestamp");
    gql_ts
        .mock_ok("ListDaemonFleet", "daemons", json!([bad]))
        .await;
    assert!(matches!(
        gql_ts.client().list_fleet().await,
        Err(DaemonServiceError::MalformedResponse(m)) if m.contains("enrolled_at")
    ));
}
