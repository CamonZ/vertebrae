use serde_json::{Value, json};
use uuid::Uuid;
use wiremock::matchers::{body_string_contains, method};
use wiremock::{Mock, MockServer, ResponseTemplate};

use super::*;
use crate::SacrumConfig;

const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";

async fn listed(
    answer: Value,
) -> Result<Option<Vec<RequiredRevisions>>, crate::daemon_service::DaemonServiceError> {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(body_string_contains("required_revisions"))
        .respond_with(ResponseTemplate::new(200).set_body_json(answer))
        .expect(1)
        .mount(&server)
        .await;
    let config = SacrumConfig::new(server.uri(), "token".into(), "irrelevant".into());

    GraphqlClient::new(config).list_required_revisions().await
}

#[tokio::test]
async fn needed_commits_come_with_every_remote_they_can_be_on() {
    let (folder, plain) = (Uuid::from_u128(1), Uuid::from_u128(2));
    let answer = json!({ "data": { "projects": [
        {
            "id": folder,
            "origin": "example.com/team/market",
            "repositories": [{ "origin": "example.com/team/gateway" }],
            "required_revisions": [REVISION],
        },
        { "id": plain, "origin": null, "repositories": [], "required_revisions": [] },
    ] } });

    assert_eq!(
        listed(answer).await.unwrap().unwrap(),
        [
            RequiredRevisions {
                project_id: folder.into(),
                origins: vec![
                    "example.com/team/market".into(),
                    "example.com/team/gateway".into()
                ],
                revisions: vec![REVISION.into()],
            },
            RequiredRevisions {
                project_id: plain.into(),
                origins: Vec::new(),
                revisions: Vec::new(),
            },
        ]
    );
}

/// An older Sacrum is not one that needs nothing, and a refusal is neither.
#[tokio::test]
async fn an_older_sacrum_is_told_apart_from_a_failure() {
    let error = |message: &str| json!({ "errors": [{ "message": message }] });
    let old = error("Cannot query field \"required_revisions\" on type \"Project\".");

    assert_eq!(listed(old).await.unwrap(), None);
    assert!(listed(error("unauthorized")).await.is_err());
}
