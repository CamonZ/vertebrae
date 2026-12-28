use super::*;
use serde_json::{json, Value};
use wiremock::{
    matchers::{header, method, path, query_param},
    Mock, MockServer, ResponseTemplate,
};

const RUNS: &str = "/repos/example/demo-repo/actions/runs";

fn repo() -> RepoRef {
    RepoRef::new("github.com", "example", "demo-repo")
}

fn token() -> GitHubToken {
    GitHubToken::new("gho_synthetic_token").unwrap()
}

fn job(id: u64, status: &str, conclusion: Option<&str>, runner: Option<u64>) -> Value {
    json!({
        "id": id, "name": format!("job {id}"), "html_url": null,
        "status": status, "conclusion": conclusion, "runner_id": runner, "steps": [],
        "created_at": "2026-12-28T14:17:12Z",
        "started_at": "2026-12-28T14:17:20Z",
        "completed_at": conclusion.map(|_| "2026-12-28T14:18:26Z"),
    })
}

async fn mount(server: &MockServer, at: String, page: Option<&str>, body: Value) {
    let mut mock = Mock::given(method("GET")).and(path(at));
    if let Some(page) = page {
        mock = mock.and(query_param("page", page));
    }
    mock.respond_with(ResponseTemplate::new(200).set_body_json(body))
        .expect(1)
        .mount(server)
        .await;
}

#[tokio::test]
async fn a_named_attempt_is_read_with_the_workflows_it_called() {
    let server = MockServer::start().await;
    let body = json!({
        "id": 9, "name": "CI", "html_url": "https://github.com/example/demo-repo/actions/runs/9",
        "event": "pull_request", "run_attempt": 1, "status": "completed",
        "run_started_at": "2026-12-28T14:00:00Z", "head_sha": "abc",
        "path": ".github/workflows/ci.yml@refs/heads/main",
        "referenced_workflows": [{ "path": "example/demo-repo/.github/workflows/a.yml@abc", "sha": "abc", "ref": "x" }]
    });
    mount(&server, format!("{RUNS}/9/attempts/1"), None, body).await;
    let client = GitHubClient::with_base_url(&server.uri()).unwrap();

    let run = client
        .actions_run(&token(), &repo(), 9, Some(1))
        .await
        .unwrap();
    assert_eq!(run.path, ".github/workflows/ci.yml");
    assert!(run.finished);
    assert_eq!(run.referenced_workflows[0].sha, "abc");
}

/// GitHub fills `started_at` for jobs that have not started.
#[tokio::test]
async fn only_a_job_that_had_a_runner_has_a_start() {
    let server = MockServer::start().await;
    let jobs = json!({ "total_count": 5, "jobs": [
        job(1, "completed", Some("success"), Some(7)),
        job(2, "in_progress", None, Some(7)),
        job(3, "queued", None, None),
        job(4, "completed", Some("cancelled"), Some(0)),
        job(5, "completed", Some("skipped"), None),
    ] });
    mount(&server, format!("{RUNS}/9/attempts/2/jobs"), None, jobs).await;
    let client = GitHubClient::with_base_url(&server.uri()).unwrap();

    let jobs = client
        .actions_run_jobs(&token(), &repo(), 9, 2)
        .await
        .unwrap();
    let started: Vec<bool> = jobs.iter().map(|job| job.started_at.is_some()).collect();
    assert_eq!(started, [true, true, false, false, false]);
    assert_eq!(jobs[3].status, CheckStatus::Failed);
    assert_eq!(jobs[4].outcome, Some(CheckOutcome::Skipped));
}

#[tokio::test]
async fn every_page_of_jobs_is_read() {
    let server = MockServer::start().await;
    let page = |ids: std::ops::Range<u64>| {
        let jobs: Vec<Value> = ids
            .map(|id| job(id, "completed", Some("success"), Some(7)))
            .collect();
        json!({ "total_count": 130, "jobs": jobs })
    };
    let at = format!("{RUNS}/9/attempts/1/jobs");
    mount(&server, at.clone(), Some("1"), page(0..100)).await;
    mount(&server, at, Some("2"), page(100..130)).await;
    let client = GitHubClient::with_base_url(&server.uri()).unwrap();

    let jobs = client
        .actions_run_jobs(&token(), &repo(), 9, 1)
        .await
        .unwrap();
    assert_eq!(jobs.len(), 130);
}

#[tokio::test]
async fn a_workflow_file_is_read_raw_and_once_per_commit() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(
            "/repos/example/demo-repo/contents/.github/workflows/ci.yml",
        ))
        .and(query_param("ref", "abc"))
        .and(header("accept", RAW))
        .respond_with(ResponseTemplate::new(200).set_body_string("jobs: {}"))
        .expect(1)
        .mount(&server)
        .await;
    let client = GitHubClient::with_base_url(&server.uri()).unwrap();

    for _ in 0..2 {
        let text = client
            .workflow_file(&token(), &repo(), ".github/workflows/ci.yml", "abc")
            .await
            .unwrap();
        assert_eq!(&*text, "jobs: {}");
    }
    let other = client
        .workflow_file(&token(), &repo(), ".github/workflows/ci.yml", "def")
        .await;
    assert!(matches!(other, Err(GitHubError::NotFound { .. })));
}

#[test]
fn the_file_cache_drops_the_oldest_and_never_keeps_a_huge_file() {
    let cache = WorkflowFileCache::default();
    for index in 0..=CACHED_FILES {
        cache.insert(index.to_string(), "x".into());
    }
    assert!(cache.get("0").is_none());
    assert!(cache.get("1").is_some());
    cache.insert("huge".into(), "x".repeat(MAX_CACHED_FILE_BYTES + 1).into());
    assert!(cache.get("huge").is_none());
}
