use serde_json::{Value, json};
use vertebrae_core::fixture_id as fid;
use wiremock::matchers::{body_string_contains, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::client::GraphqlClient;
use crate::config::SacrumConfig;

pub(crate) struct MockGql {
    pub(crate) server: MockServer,
    pub(crate) client: GraphqlClient,
}

impl MockGql {
    pub(crate) async fn start() -> Self {
        Self::start_for_project(fid("test-project")).await
    }

    pub(crate) async fn start_for_project(project_id: String) -> Self {
        let server = MockServer::start().await;
        let config = SacrumConfig::new(server.uri(), "test-token".to_string(), project_id);
        let client = GraphqlClient::new(config);

        Self { server, client }
    }

    pub(crate) fn client(&self) -> &GraphqlClient {
        &self.client
    }

    pub(crate) async fn mock_ok(&self, needle: &str, field: &str, data: Value) {
        self.mock_raw(needle, json!({ "data": { field: data } }))
            .await;
    }

    pub(crate) async fn mock_ok_table(&self, routes: &[(&str, &str, Value)]) {
        for (needle, field, data) in routes {
            self.mock_ok(needle, field, data.clone()).await;
        }
    }

    pub(crate) async fn mock_ok_once(&self, needle: &str, field: &str, data: Value) {
        self.mock_raw_once(needle, json!({ "data": { field: data } }))
            .await;
    }

    pub(crate) async fn mock_raw(&self, needle: &str, body: Value) {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains(needle))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .mount(&self.server)
            .await;
    }

    pub(crate) async fn mock_raw_once(&self, needle: &str, body: Value) {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains(needle))
            .respond_with(ResponseTemplate::new(200).set_body_json(body))
            .up_to_n_times(1)
            .mount(&self.server)
            .await;
    }

    pub(crate) async fn mock_error(&self, needle: &str, message: &str) {
        self.mock_raw(needle, json!({ "errors": [{ "message": message }] }))
            .await;
    }

    pub(crate) async fn mock_status(&self, needle: &str, status: u16, body: &str) {
        Mock::given(method("POST"))
            .and(path("/graphql"))
            .and(body_string_contains(needle))
            .respond_with(ResponseTemplate::new(status).set_body_string(body))
            .mount(&self.server)
            .await;
    }

    pub(crate) async fn requests(&self) -> Vec<Value> {
        self.server
            .received_requests()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|req| serde_json::from_slice(&req.body).unwrap_or(Value::Null))
            .collect()
    }
}

pub(crate) fn dummy_client() -> GraphqlClient {
    GraphqlClient::new(SacrumConfig::new(
        "http://localhost:4000".to_string(),
        "test-token".to_string(),
        fid("test-project"),
    ))
}

pub(crate) fn task_json(id: &str, title: &str) -> Value {
    json!({
        "id": fid(id),
        "project_id": fid("test-project"),
        "title": title,
        "level": "task",
        "archived": false,
    })
}

pub(crate) fn workflow_json(id: &str, name: &str) -> Value {
    json!({
        "id": fid(id),
        "name": name,
        "project_id": fid("test-project"),
        "workflow_steps": [],
    })
}

pub(crate) fn step_json(id: &str, name: &str, workflow_id: &str, order: i32) -> Value {
    json!({
        "id": fid(id),
        "name": name,
        "step_type": "llm_inference",
        "step_order": order,
        "workflow_id": fid(workflow_id),
    })
}

pub(crate) fn execution_json(id: &str, task_id: &str, workflow_id: &str, status: &str) -> Value {
    json!({
        "id": fid(id),
        "task_id": fid(task_id),
        "workflow_id": fid(workflow_id),
        "step_name": "review",
        "status": status,
        "inserted_at": "2024-01-01T00:00:00Z",
        "updated_at": "2024-01-01T00:01:00Z",
    })
}

pub(crate) fn task_run_json(id: &str, task_id: &str, workflow_id: &str, status: &str) -> Value {
    json!({
        "id": fid(id),
        "project_id": fid("test-project"),
        "task_id": fid(task_id),
        "workflow_id": fid(workflow_id),
        "status": status,
        "active_workers": 0,
        "started_at": "2024-01-01T00:00:00Z",
        "inserted_at": "2024-01-01T00:00:00Z",
        "updated_at": "2024-01-01T00:00:00Z",
    })
}
