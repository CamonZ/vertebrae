use super::*;
use hegel::{HealthCheck, TestCase, generators as gs};
use serde_json::{Value, json};
use std::collections::BTreeMap;

const CHECKOUTS: [&str; 2] = ["first", "second"];
const STEPS: usize = 4;

#[derive(Clone, Copy, Debug)]
enum Action {
    /// Add the project, or move it when it is already configured.
    Configure(usize),
    Remove,
    Dispatch(usize),
    /// A dispatch that was accepted just before the last configuration change.
    DispatchLate(usize),
    DispatchMalformed(usize),
    Finish(usize),
}

/// What became of a step the first time the project accepted it.
#[derive(Debug)]
enum Outcome {
    Running { checkout: usize },
    Completed { checkout: usize },
    Refused,
}

/// Which outcomes are due, kept apart from the actor.
#[derive(Default)]
struct Expected {
    checkout: Option<usize>,
    outcomes: BTreeMap<usize, Outcome>,
}

impl Expected {
    fn is_busy(&self) -> bool {
        self.outcomes
            .values()
            .any(|outcome| matches!(outcome, Outcome::Running { .. }))
    }

    /// Whether this is the dispatch that decides the step's outcome.
    fn accepts(&self, step: usize) -> bool {
        self.checkout.is_some() && !self.outcomes.contains_key(&step)
    }
}

struct Project {
    home: tempfile::TempDir,
    server: wiremock::MockServer,
    /// Absent once a removed project has nothing left to do.
    actor: Option<(ActorRef<ProjectMessage>, tokio::task::JoinHandle<()>)>,
}

impl Project {
    async fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        for checkout in CHECKOUTS {
            std::fs::create_dir(home.path().join(checkout)).unwrap();
        }
        Self {
            home,
            server: provider_execution_server().await,
            actor: None,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.home.path().canonicalize().unwrap().join(name)
    }

    fn cast(&self, message: ProjectMessage) {
        if let Some((actor, _)) = &self.actor {
            actor.cast(message).unwrap();
        }
    }

    fn dispatch(&self, payload: Value) {
        self.cast(ProjectMessage::ChannelEvent(msg(
            "daemon:test",
            "run_step",
            payload,
        )));
    }

    async fn configure(&mut self, checkout: usize) {
        let root = self.path(CHECKOUTS[checkout]);
        if self.actor.is_some() {
            self.cast(ProjectMessage::Configure(Some(root)));
            return;
        }

        let mut config = test_execute_config(
            &self.server,
            Arc::new(ScriptWorker::default()),
            self.path("receipts"),
        );
        config.project_root = root;
        self.actor = Some(Actor::spawn(None, ProjectSupervisor, config).await.unwrap());
    }

    async fn stopped(&mut self) {
        if let Some((_, handle)) = self.actor.take() {
            tokio::time::timeout(Duration::from_secs(10), handle)
                .await
                .expect("a removed project stops when it has nothing left to do")
                .unwrap();
        }
    }

    async fn updates(&self, step: usize, count: usize) -> Vec<Value> {
        let of_step = |updates: &[Value]| -> Vec<Value> {
            let id = step_id(step);
            let updates = updates.iter().filter(|update| update["id"] == id.as_str());
            updates.cloned().collect()
        };
        of_step(&execution_updates(&self.server, |all| of_step(all).len() >= count).await)
    }
}

fn step_id(step: usize) -> String {
    vertebrae_core::fixture_id(&format!("checkout-step-{step}"))
}

/// Record the directory it starts in, wait to be finished, then print it. A
/// failed test removes the record, which ends the wait too.
fn payload(step: usize) -> Value {
    let command = format!(
        "pwd -P >> ../started-{step}; \
         while [ -e ../started-{step} ] && [ ! -e ../finish-{step} ]; do sleep 0.01; done; pwd -P"
    );
    let mut payload = execute_payload();
    payload["id"] = json!(step_id(step));
    payload["script"] = json!(format!(
        r#"vtb::cmd::run("/bin/sh", ["-c", {}], #{{}}).stdout"#,
        json!(command)
    ));
    payload["output_schema"] = json!({"type": "string"});
    payload
}

fn execute_message(step: usize) -> ProjectMessage {
    let parsed = parse_run_step_payload(&payload(step)).unwrap();
    let step_config = build_step_config_from_payload(&parsed).unwrap();
    ProjectMessage::ExecuteStep {
        execution_id: parsed.id,
        task_id: parsed.task_id,
        step_config: Box::new(step_config),
        worktree: None,
    }
}

async fn apply(action: Action, project: &mut Project, expected: &mut Expected) {
    match action {
        Action::Configure(checkout) => {
            project.configure(checkout).await;
            expected.checkout = Some(checkout);
        }
        Action::Remove => {
            project.cast(ProjectMessage::Configure(None));
            expected.checkout = None;
        }
        Action::Dispatch(step) | Action::DispatchLate(step) => {
            if matches!(action, Action::Dispatch(_)) {
                project.dispatch(payload(step));
            } else {
                project.cast(execute_message(step));
            }

            if expected.accepts(step) {
                let checkout = expected.checkout.unwrap();
                expected
                    .outcomes
                    .insert(step, Outcome::Running { checkout });
                wait_for_file(&project.path(&format!("started-{step}"))).await;
            }
        }
        Action::DispatchMalformed(step) => {
            project.dispatch(json!({"id": step_id(step)}));

            if expected.accepts(step) {
                expected.outcomes.insert(step, Outcome::Refused);
                project.updates(step, 1).await;
            }
        }
        Action::Finish(step) => {
            if let Some(Outcome::Running { checkout }) = expected.outcomes.get(&step) {
                let completed = Outcome::Completed {
                    checkout: *checkout,
                };
                std::fs::write(project.path(&format!("finish-{step}")), "").unwrap();
                project.updates(step, 2).await;
                expected.outcomes.insert(step, completed);
            }
        }
    }

    if expected.checkout.is_none() && !expected.is_busy() {
        project.stopped().await;
    }
}

async fn check(step: usize, project: &Project, outcome: Option<&Outcome>) {
    let updates = project.updates(step, 0).await;
    let statuses: Vec<_> = updates.iter().map(|u| u["status"].clone()).collect();
    let started = std::fs::read_to_string(project.path(&format!("started-{step}"))).ok();

    match outcome {
        Some(Outcome::Completed { checkout }) => {
            let directory = format!("{}\n", project.path(CHECKOUTS[*checkout]).display());
            assert_eq!(statuses, ["in_progress", "completed"], "step {step}");
            assert_eq!(updates[1]["output"], json!(directory).to_string());
            assert_eq!(started, Some(directory), "step {step} started once");
        }
        Some(Outcome::Refused) => {
            assert_eq!(statuses, ["failed"], "step {step}");
            assert_eq!(started, None, "step {step}");
        }
        Some(Outcome::Running { .. }) => panic!("step {step} was left running"),
        None => {
            assert!(updates.is_empty(), "step {step} was ignored: {updates:?}");
            assert_eq!(started, None, "step {step} was ignored");
        }
    }
}

/// Steps start only in the checkout configured when they are accepted, and
/// each reports one result from there, wherever the project has moved since.
async fn replay(history: Vec<Action>) {
    let mut project = Project::new().await;
    let mut expected = Expected::default();
    let finish = (0..STEPS).map(Action::Finish);

    for action in history.into_iter().chain([Action::Remove]).chain(finish) {
        apply(action, &mut project, &mut expected).await;
    }

    assert!(project.actor.is_none());
    for step in 0..STEPS {
        check(step, &project, expected.outcomes.get(&step)).await;
    }
    let receipts = Receipts::open(project.path("receipts")).unwrap();
    assert!(receipts.recovery.is_empty(), "{:?}", receipts.recovery);
}

fn run(history: Vec<Action>) {
    tokio::runtime::Runtime::new()
        .unwrap()
        .block_on(replay(history));
}

#[hegel::test(suppress_health_check = [HealthCheck::TooSlow])]
fn steps_belong_to_the_checkout_that_accepted_them(tc: TestCase) {
    let length = tc.draw(gs::integers::<usize>().min_value(4).max_value(20));
    let mut history = vec![Action::Configure(0)];

    for _ in 0..length {
        let step = tc.draw(gs::integers::<usize>().max_value(STEPS - 1));
        history.push(match tc.draw(gs::integers::<u8>().max_value(13)) {
            0..=2 => Action::Dispatch(step),
            3..=4 => Action::Finish(step),
            5..=6 => Action::Remove,
            7..=8 => Action::Configure(step % CHECKOUTS.len()),
            9..=10 => Action::DispatchLate(step),
            _ => Action::DispatchMalformed(step),
        });
    }

    run(history);
}

#[test]
fn a_removed_project_finishes_its_step_and_ignores_every_dispatch() {
    run(vec![
        Action::Configure(0),
        Action::Dispatch(0),
        Action::Configure(1),
        Action::Remove,
        Action::Dispatch(1),
        Action::DispatchLate(2),
        Action::DispatchMalformed(3),
        Action::Finish(0),
        Action::Configure(1),
        Action::Dispatch(0),
        Action::Dispatch(1),
    ]);
}
