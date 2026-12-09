use super::*;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Mutex;
use wiremock::{Mock, MockServer, Request, ResponseTemplate, matchers::method};

#[derive(Default)]
struct Backend {
    available: bool,
    commit_before_loss: bool,
    commits: HashMap<String, Value>,
    terminal_requests: Vec<Value>,
}

impl Backend {
    fn respond(&mut self, request: &Request) -> ResponseTemplate {
        let body: Value = request.body_json().unwrap();
        let vars = &body["variables"];
        let id = vars["id"].as_str().unwrap();
        if body["query"]
            .as_str()
            .unwrap()
            .contains("update_step_execution")
        {
            if vars["status"] != "in_progress" {
                self.terminal_requests.push(vars.clone());
                if self.available || self.commit_before_loss {
                    assert_eq!(
                        self.commits
                            .entry(id.to_owned())
                            .or_insert_with(|| vars.clone()),
                        vars
                    );
                }
                if !self.available {
                    return ResponseTemplate::new(503);
                }
            }
            return acknowledge_execution(request);
        }
        let terminal = self.commits.get(id);
        ResponseTemplate::new(200).set_body_json(json!({"data":{"step_execution":{
            "id":id,"task_id":vertebrae_core::fixture_id("task"),"workflow_id":vertebrae_core::fixture_id("workflow"),"step_name":id,
            "status":terminal.map_or(json!("in_progress"), |v| v["status"].clone()),
            "output":terminal.map(|v| &v["output"])
        }}}))
    }
}

fn marker_payload(id: &str) -> Value {
    let mut payload = execute_payload();
    payload["id"] = json!(vertebrae_core::fixture_id(id));
    payload["script"] = json!(format!(
        r#"vtb::cmd::run("/bin/sh", ["-c", "echo {id} >> markers"], #{{}}).exit_code"#
    ));
    payload["output_schema"] = json!({"type":"integer"});
    payload
}

fn dispatch(actor: &ActorRef<ProjectMessage>, id: &str) {
    actor
        .cast(ProjectMessage::ChannelEvent(msg(
            "daemon:test",
            "run_step",
            marker_payload(id),
        )))
        .unwrap();
}

async fn wait_until(mut predicate: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !predicate() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
}

fn acknowledged(dir: &Path, id: &str) -> bool {
    std::fs::read(dir.join(format!("{}.json", vertebrae_core::fixture_id(id))))
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Receipt>(&bytes).ok())
        .is_some_and(|receipt| matches!(receipt, Receipt::Acknowledged))
}

#[tokio::test]
async fn marker_oracle_across_rejection_lost_ack_and_restart() {
    for restart in [false, true] {
        for commit_before_loss in [false, true] {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().join("receipts");
            let server = MockServer::start().await;
            let backend = Arc::new(Mutex::new(Backend {
                commit_before_loss,
                ..Backend::default()
            }));
            let responder = Arc::clone(&backend);
            Mock::given(method("POST"))
                .respond_with(move |r: &Request| responder.lock().unwrap().respond(r))
                .mount(&server)
                .await;
            let config = || {
                let mut config =
                    test_execute_config(&server, Arc::new(ScriptWorker::default()), dir.clone());
                config.project_id = "recovery".into();
                config.project_root = temp.path().into();
                config
            };
            let (mut actor, mut handle) = Actor::spawn(None, ProjectSupervisor, config())
                .await
                .unwrap();
            dispatch(&actor, "A");
            dispatch(&actor, "A");
            wait_until(|| !backend.lock().unwrap().terminal_requests.is_empty()).await;
            if restart {
                actor.stop(None);
                handle.await.unwrap();
                backend.lock().unwrap().available = true;
                (actor, handle) = Actor::spawn(None, ProjectSupervisor, config())
                    .await
                    .unwrap();
            } else {
                backend.lock().unwrap().available = true;
            }
            wait_until(|| acknowledged(&dir, "A")).await;
            dispatch(&actor, "A");
            dispatch(&actor, "B");
            wait_until(|| acknowledged(&dir, "B")).await;
            actor.stop(None);
            handle.await.unwrap();
            assert_eq!(
                std::fs::read_to_string(temp.path().join("markers")).unwrap(),
                "A\nB\n"
            );
            let backend = backend.lock().unwrap();
            assert_eq!(
                backend.commits[&vertebrae_core::fixture_id("A")]["status"],
                "completed"
            );
            assert_eq!(
                backend.commits[&vertebrae_core::fixture_id("A")]["output"],
                "0"
            );
            assert_eq!(backend.terminal_requests.len(), 3);
            assert_eq!(
                backend.terminal_requests[0],
                backend.commits[&vertebrae_core::fixture_id("A")]
            );
        }
    }
}

#[tokio::test]
async fn restart_after_external_effect_without_outcome_suppresses_redelivery() {
    const CRASH_DIR: &str = "VTB_RECEIPT_CRASH_TEST_DIR";
    if let Some(path) = std::env::var_os(CRASH_DIR) {
        let root = PathBuf::from(path);
        let server = execution_server().await;
        let mut config = test_execute_config(
            &server,
            Arc::new(ScriptWorker::default()),
            root.join("receipts"),
        );
        config.project_root = root.clone();
        let (actor, _handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
        let mut payload = marker_payload("A");
        payload["script"] = json!(format!(
            "{}; loop {{}}",
            payload["script"].as_str().unwrap()
        ));
        actor
            .cast(ProjectMessage::ChannelEvent(msg(
                "daemon:test",
                "run_step",
                payload,
            )))
            .unwrap();
        wait_until(|| {
            std::fs::read_to_string(root.join("markers")).is_ok_and(|text| text == "A\n")
        })
        .await;
        std::process::exit(19);
    }

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("receipts");
    let crash = tokio::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "actors::project_supervisor::tests::recovery::restart_after_external_effect_without_outcome_suppresses_redelivery"])
        .env(CRASH_DIR,temp.path()).status().await.unwrap();
    assert_eq!(
        crash.code(),
        Some(19),
        "child must exit between effect and terminal persistence"
    );
    let server = execution_server().await;
    let mut config = test_execute_config(&server, Arc::new(ScriptWorker::default()), dir.clone());
    config.project_root = temp.path().into();
    let (actor, handle) = Actor::spawn(None, ProjectSupervisor, config).await.unwrap();
    dispatch(&actor, "A");
    dispatch(&actor, "B");
    wait_until(|| acknowledged(&dir, "B")).await;
    actor.stop(None);
    handle.await.unwrap();
    assert_eq!(
        std::fs::read_to_string(temp.path().join("markers")).unwrap(),
        "A\nB\n"
    );
    assert!(matches!(
        Receipts::open(dir)
            .unwrap()
            .read(&vertebrae_core::fixture_id("A"))
            .unwrap(),
        Some(Receipt::Started)
    ));
}
