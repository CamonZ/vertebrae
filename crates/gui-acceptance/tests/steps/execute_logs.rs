//! Execute traces rendered by the GUI. Daemon acceptance checks the stored rows
//! in `run_logs.feature`.

use std::time::{Duration, Instant};

use cucumber::{given, then, when};
use fantoccini::Locator;

use crate::GuiWorld;

#[given("I create the execute logging fixture")]
async fn create_execute_log_step(world: &mut GuiWorld) {
    let workflow_id = world.workflow_id.clone().expect("workflow");
    let script = r#"
        vtb::log::info("execute-info");
        let result = vtb::cmd::run("sh", [], #{
            stdin: "printf 'execute-stdout\\n'; for i in $(seq 60); do if test -f execute-release; then printf final-line; printf stderr >&2; exit 3; fi; sleep 1; done; exit 99"
        });
        vtb::log::info("execute-done");
        result
    "#;
    let schema = r#"{"type":"object","required":["exit_code","stdout","stderr"],"properties":{"exit_code":{"const":3},"stdout":{"const":"execute-stdout\nfinal-line"},"stderr":{"const":"stderr"}}}"#;
    world
        .run_vtb(&[
            "step",
            "add",
            "Execute Logs",
            "--workflow",
            &workflow_id,
            "--step-type",
            "execute",
            "--script",
            script,
            "--output-schema",
            schema,
        ])
        .await;
    assert_eq!(world.last_exit_code, 0, "{}", world.last_stderr);
    let step_id = world
        .extract_step_id_from_output()
        .expect("execute step ID");
    world.track_step(step_id.clone());
    world.step_id = Some(step_id);
}

#[when("I release the execute command")]
async fn signal_execute_command(world: &mut GuiWorld) {
    let dir = world.temp_dir.as_ref().expect("project path");
    std::fs::write(dir.join("execute-release"), "").expect("signal the command");
}

#[then(expr = "the execute trace shows these messages in order {string}")]
async fn execute_trace_messages(world: &mut GuiWorld, expected: String) {
    let wd = world.wd();
    let client = wd.lock().await;
    let deadline = Instant::now() + Duration::from_secs(20);
    let expected_texts: Vec<_> = expected.split(',').collect();
    loop {
        let mut texts = Vec::new();
        for element in client
            .find_all(Locator::Css(
                "[data-testid='run-pane-scroll'] .evrow--agent .evprose, [data-testid='run-pane-scroll'] .tool-activity-label",
            ))
            .await
            .unwrap_or_default()
        {
            if let Ok(Some(text)) = element.prop("textContent").await {
                texts.push(text.trim().to_owned());
            }
        }
        if texts == expected_texts {
            world.screenshot(&client, "execute-trace-logs").await;
            break;
        }
        assert!(
            Instant::now() < deadline,
            "expected {expected_texts:?}, saw {texts:?}"
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}
