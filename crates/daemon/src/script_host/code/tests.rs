//! `vtb::code` through a real Rhai attempt: a git fixture worktree named
//! `vertebrae-<short id>`, a mocked Sacrum holding the ticket and its
//! `code-scores` artifact, and an in-process fake scorer listening on the
//! data directory's socket as if another client had started it.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hegel::{HealthCheck, TestCase, generators as gs};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use vertebrae_code_scoring::wire::{self, Priority, Rejection, Request, Response};
use vertebrae_code_scoring::{Outcome, Scores, pinned, scorer};
use vertebrae_core::models::ExecuteConfig;
use vertebrae_test_executables::fake_executable;
use vertebrae_worktree_changes::comparison::{self, ComparisonEndpoint, ComparisonRequest};
use vertebrae_worktree_changes::scores::{Document, UnitRef};
use vertebrae_worktree_changes::units::{self, UnitScope};
use vertebrae_worktree_changes::walk::{self, StepKind};
use wiremock::{MockServer, Request as HttpRequest, Respond, ResponseTemplate};

use super::super::test_support::{self, PROJECT, sacrum_requests};
use super::{Installation, NAMESPACE};
use crate::actors::step_executor::StepResult;
use crate::script_worker::{ScriptAttempt, ScriptScope, ScriptWorker};

const TICKET: &str = "c6d936e5-0000-4000-8000-000000000001";
const SHORT: &str = "c6d936e5";
const TITLE: &str = "Expose worktree splitting to workflows";
const SECRET: &str = "CONTENTS_NEVER_LEAVE_THE_HOST";
const STRONG: &str = "s9_7_method_does_unrelated_tasks";
const MODERATE: &str = "s5_2_shared_global_state";
const LIMIT: Duration = Duration::from_secs(20);

/// A worktree on branch `ticket` whose uncommitted edits change a Rust and
/// a TypeScript file against `master`.
struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
}

impl Fixture {
    fn new(rust_edits: &[bool], typescript_edits: &[bool]) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join(format!("vertebrae-{SHORT}"));
        std::fs::create_dir(&root).unwrap();

        let fixture = Self { _temp: temp, root };
        fixture.git(&["init", "-q", "-b", "master"]);
        fixture.write("src/lib.rs", &rust(rust_edits.len(), &[]));
        fixture.write("web/app.ts", &typescript(typescript_edits.len(), &[]));
        fixture.write("README.md", "unchanged\n");
        fixture.git(&["add", "."]);
        fixture.git(&["commit", "-q", "-m", "initial"]);
        fixture.git(&["checkout", "-q", "-b", "ticket"]);
        fixture.write("src/lib.rs", &rust(rust_edits.len(), rust_edits));
        fixture.write(
            "web/app.ts",
            &typescript(typescript_edits.len(), typescript_edits),
        );
        fixture
    }

    fn write(&self, path: &str, contents: &str) {
        let path = self.root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, contents).unwrap();
    }

    fn git(&self, args: &[&str]) {
        let mut command = Command::new("git");
        for variable in [
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_COMMON_DIR",
            "GIT_CONFIG",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
            "GIT_DIR",
            "GIT_GRAFT_FILE",
            "GIT_IMPLICIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_NO_REPLACE_OBJECTS",
            "GIT_OBJECT_DIRECTORY",
            "GIT_PREFIX",
            "GIT_REPLACE_REF_BASE",
            "GIT_SHALLOW_FILE",
            "GIT_WORK_TREE",
        ] {
            command.env_remove(variable);
        }
        let status = command
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(args)
            .current_dir(&self.root)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?}");
    }

    fn path(&self) -> String {
        self.root.display().to_string()
    }
}

fn rust(functions: usize, edits: &[bool]) -> String {
    (0..functions)
        .map(|index| {
            let body = if edits.get(index) == Some(&true) {
                format!("    let value = {index} * 2;\n    value + 1\n")
            } else {
                format!("    {index}\n")
            };
            format!("pub fn function_{index}() -> u32 {{\n    // {SECRET}\n{body}}}\n\n")
        })
        .collect()
}

fn typescript(functions: usize, edits: &[bool]) -> String {
    (0..functions)
        .map(|index| {
            let body = if edits.get(index) == Some(&true) {
                format!("  const value = {index} * 2;\n  return value + 1;\n")
            } else {
                format!("  return {index};\n")
            };
            format!("export function handler{index}(): number {{\n  // {SECRET}\n{body}}}\n\n")
        })
        .collect()
}

fn branch_changes(root: &Path) -> comparison::WorktreeChanges {
    comparison::load_comparison(
        root,
        ComparisonRequest {
            base: None,
            target: ComparisonEndpoint::WorkingTree,
            merge_base: true,
        },
    )
    .unwrap()
}

/// The units the GUI's path produces for the fixture's whole-branch
/// comparison with the ticket's title.
fn crate_units(root: &Path) -> Vec<Value> {
    let changes = branch_changes(root);

    changes
        .files
        .iter()
        .flat_map(|change| {
            units::units(root, &changes.comparison, change, TITLE)
                .unwrap()
                .into_iter()
                .map(|unit| {
                    let (kind, hunk) = match &unit.scope {
                        UnitScope::Hunk { id } => ("hunk", Some(id.clone())),
                        UnitScope::Diff => ("diff", None),
                        UnitScope::Block => ("block", None),
                        UnitScope::Function => ("function", None),
                        UnitScope::File => ("file", None),
                    };
                    json!({
                        "path": change.path, "kind": kind, "hunk": hunk,
                        "start": unit.lines.start, "end": unit.lines.end,
                        "key": unit.job.key(),
                        "declarations": unit.declarations.iter().map(ToString::to_string).collect::<Vec<_>>(),
                        "fingerprint": unit.fingerprint,
                    })
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn unit_refs(root: &Path) -> Vec<UnitRef> {
    let changes = branch_changes(root);

    changes
        .files
        .iter()
        .flat_map(|change| {
            units::units(root, &changes.comparison, change, TITLE)
                .unwrap()
                .into_iter()
                .map(|unit| UnitRef {
                    path: change.path.clone(),
                    key: unit.job.key(),
                    scope: unit.scope,
                    lines: unit.lines,
                })
        })
        .collect()
}

fn walk_hunks(root: &Path) -> Vec<(String, String)> {
    branch_changes(root)
        .files
        .iter()
        .flat_map(walk::steps)
        .filter_map(|step| match step.kind {
            StepKind::Hunk { hunk, .. } | StepKind::Piece { hunk, .. } => Some((step.id, hunk)),
            StepKind::WholeFile => None,
        })
        .collect()
}

fn hunk_units(split: &Value) -> Vec<(String, Value)> {
    split["files"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|file| {
            file["units"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|unit| unit["kind"] == "hunk")
                .map(|unit| (file["path"].as_str().unwrap().to_owned(), unit.clone()))
        })
        .collect()
}

fn split_units(split: &Value) -> Vec<Value> {
    split["files"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|file| {
            file["units"].as_array().unwrap().iter().map(|unit| {
                json!({
                    "path": file["path"], "kind": unit["kind"], "hunk": unit.get("hunk"),
                    "start": unit["lines"]["start"], "end": unit["lines"]["end"],
                    "key": unit["key"], "declarations": unit["declarations"],
                    "fingerprint": unit.get("fingerprint"),
                })
            })
        })
        .collect()
}

/// Sacrum with the ticket and at most one artifact attached to it.
#[derive(Clone, Default)]
struct Sacrum {
    artifact: Arc<Mutex<Option<Value>>>,
}

impl Sacrum {
    fn document(&self) -> Option<Value> {
        let artifact = self.artifact.lock().unwrap();
        artifact
            .as_ref()
            .map(|artifact| serde_json::from_str(artifact["body"].as_str().unwrap()).unwrap())
    }

    fn stored_keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .document()
            .map(|document| {
                document["units"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        keys.sort();
        keys.dedup();
        keys
    }
}

impl Respond for Sacrum {
    fn respond(&self, request: &HttpRequest) -> ResponseTemplate {
        let body: Value = serde_json::from_slice(&request.body).unwrap();
        let query = body["query"].as_str().unwrap();
        let vars = &body["variables"];
        let mut artifact = self.artifact.lock().unwrap();
        let not_found = || {
            ResponseTemplate::new(200)
                .set_body_json(json!({"data": null, "errors": [{"message": "not_found"}]}))
        };
        let stored = |vars: &Value, id: &str, previous: Option<&Value>| {
            let metadata = vars
                .get("metadata")
                .and_then(Value::as_str)
                .map(|raw| serde_json::from_str::<Value>(raw).unwrap())
                .or_else(|| previous.and_then(|entry| entry.get("metadata").cloned()))
                .unwrap();

            json!({
                "id": id, "filename": vars["filename"], "body": vars["body"],
                "logical_name": "code-scores",
                "metadata": metadata,
                "inserted_at": "2026-10-01T10:00:00Z", "updated_at": "2026-10-01T10:00:00Z"
            })
        };

        let data = if query.contains("query ResolveShortId(") {
            if vars["prefix"] != SHORT {
                return not_found();
            }
            json!({"resolveShortId": {"id": TICKET}})
        } else if query.contains("query GetTask(") {
            if vars["id"] != TICKET {
                return not_found();
            }
            json!({"task": {
                "id": TICKET, "project_id": PROJECT, "title": TITLE, "level": "ticket",
                "tags": [], "archived": false, "sections": [], "code_refs": [],
                "inserted_at": "2026-10-01T10:00:00Z"
            }})
        } else if query.contains("query GetArtifactByLogicalName(") {
            match artifact.as_ref() {
                Some(stored) if vars["subject_id"] == TICKET => {
                    json!({"artifactByLogicalName": stored})
                }
                _ => return not_found(),
            }
        } else if query.contains("mutation CreateArtifact(") {
            assert_eq!(vars["subject_id"], TICKET);
            let created = stored(vars, "d0000000-0000-4000-8000-000000000001", None);
            *artifact = Some(created.clone());
            json!({"createArtifact": created})
        } else if query.contains("mutation UpdateArtifact(") {
            let updated = stored(vars, vars["id"].as_str().unwrap(), artifact.as_ref());
            *artifact = Some(updated.clone());
            json!({"updateArtifact": updated})
        } else {
            panic!("unexpected Sacrum request: {query}");
        };

        ResponseTemplate::new(200).set_body_json(json!({ "data": data }))
    }
}

async fn writes(server: &MockServer) -> usize {
    sacrum_requests(server, "mutation CreateArtifact(")
        .await
        .len()
        + sacrum_requests(server, "mutation UpdateArtifact(")
            .await
            .len()
}

#[derive(Clone, Copy)]
enum Behaviour {
    Answer,
    Refuse(fn() -> Rejection),
    Hang,
}

/// What the fake scorer saw: each submitted unit's priority and key, and
/// each connection that hung up while its job was unanswered.
#[derive(Clone, Default)]
struct Seen {
    submits: Arc<Mutex<Vec<(Priority, String)>>>,
}

impl Seen {
    fn keys(&self) -> Vec<String> {
        let mut keys: Vec<String> = self
            .submits
            .lock()
            .unwrap()
            .iter()
            .map(|(_, key)| key.clone())
            .collect();
        keys.sort();
        keys
    }

    fn priorities(&self) -> Vec<Priority> {
        self.submits
            .lock()
            .unwrap()
            .iter()
            .map(|(priority, _)| *priority)
            .collect()
    }

    fn clear(&self) {
        self.submits.lock().unwrap().clear();
    }
}

/// A data directory with an installed scorer program and model, unless
/// told otherwise. The program never serves: it records that it was
/// started, so a test can tell a reused scorer from a started one.
struct DataDir {
    temp: tempfile::TempDir,
}

impl DataDir {
    fn new(program: bool, model: bool) -> Self {
        let data = Self {
            temp: tempfile::tempdir().unwrap(),
        };

        if program {
            let bin = vertebrae_installer::bin_dir_in(data.path());
            std::fs::create_dir_all(&bin).unwrap();
            let script = "touch \"$2/started\"\nexit 1\n";
            fake_executable(&bin, "vtb-scorer", script).unwrap();
        }

        if model {
            let root = pinned::models_root(data.path());
            std::fs::create_dir_all(&root).unwrap();
            let location = pinned::Location {
                local_path: Some(data.path().join("model")),
            };
            std::fs::write(
                pinned::location_file(&root),
                serde_json::to_vec(&location).unwrap(),
            )
            .unwrap();
        }

        data
    }

    fn path(&self) -> &Path {
        self.temp.path()
    }

    fn started_a_scorer(&self) -> bool {
        self.path().join("started").exists()
    }

    /// Listen as the scorer another client already started.
    fn serve(&self, behaviour: Behaviour) -> (Seen, mpsc::UnboundedReceiver<()>) {
        let directory = scorer::directory(self.path());
        std::fs::create_dir_all(&directory).unwrap();
        let listener = UnixListener::bind(scorer::socket_path(self.path())).unwrap();
        let seen = Seen::default();
        let (hung_up, hang_ups) = mpsc::unbounded_channel();

        let recorded = seen.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(connection(
                    stream,
                    behaviour,
                    recorded.clone(),
                    hung_up.clone(),
                ));
            }
        });

        (seen, hang_ups)
    }
}

async fn connection(
    mut stream: UnixStream,
    behaviour: Behaviour,
    seen: Seen,
    hung_up: mpsc::UnboundedSender<()>,
) {
    while let Ok(Some(frame)) = wire::read_frame(&mut stream).await {
        let Ok(Request::Submit {
            job,
            priority,
            units,
            ..
        }) = wire::decode_request(&frame)
        else {
            continue;
        };

        seen.submits
            .lock()
            .unwrap()
            .extend(units.as_slice().iter().map(|unit| (priority, unit.key())));

        let responses = match behaviour {
            Behaviour::Answer => units
                .as_slice()
                .iter()
                .enumerate()
                .map(|(unit, scored)| Response::Result {
                    job: job.clone(),
                    unit,
                    outcome: Outcome::Scored(scores(&scored.key())),
                })
                .collect(),
            Behaviour::Refuse(rejection) => vec![Response::Error(rejection())],
            Behaviour::Hang => Vec::new(),
        };

        for response in responses {
            let frame = wire::encode_response(&response).unwrap();
            if stream.write_all(&frame).await.is_err() {
                return;
            }
        }
    }

    if matches!(behaviour, Behaviour::Hang) {
        let _ = hung_up.send(());
    }
}

/// One strong and one moderate review signal, whatever the unit.
fn scores(key: &str) -> Scores {
    let heads = [("aposd_fn", STRONG, 0.93), ("aposd_file", MODERATE, 0.6)]
        .into_iter()
        .map(|(head, probe, probability)| (head.into(), [(probe.into(), probability)].into()))
        .collect();

    Scores {
        gguf_sha256: key.into(),
        heads,
        ui_hidden_probes: vec![],
    }
}

fn admit(server: &MockServer, data: &DataDir, script: &str) -> ScriptAttempt {
    admit_in(server, data, script, std::env::temp_dir())
}

fn admit_in(
    server: &MockServer,
    data: &DataDir,
    script: &str,
    working_dir: PathBuf,
) -> ScriptAttempt {
    let installation = Installation::At(data.path().to_path_buf());
    let worker = ScriptWorker::with_host_api(Arc::new(move |engine, host| {
        engine.register_static_module(NAMESPACE, super::module(host, installation.clone()).into());
    }));
    admit_with(&worker, server, script, working_dir)
}

fn admit_with(
    worker: &ScriptWorker,
    server: &MockServer,
    script: &str,
    working_dir: PathBuf,
) -> ScriptAttempt {
    let config = ExecuteConfig {
        version: 1,
        script: script.into(),
        context: Some(json!({
            "task": {"id": TICKET}, "execution": {}, "inputs": {},
            "steps": {}, "workflow": {}, "artifacts": {}
        })),
        output_schema: json!({}),
    };

    let scope = ScriptScope {
        working_dir,
        ..test_support::scope_for(server, TICKET)
    };

    worker.admit(config, scope, |_| {}).unwrap()
}

async fn run(server: &MockServer, data: &DataDir, script: &str) -> Value {
    let settled = tokio::time::timeout(LIMIT, admit(server, data, script).settle())
        .await
        .expect("script settles");

    test_support::completed(settled, script)
}

fn script(fixture: &Fixture, body: &str) -> String {
    body.replace("$WORKTREE", &format!("{:?}", fixture.path()))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

/// Which of one to four functions change; at least one does.
fn edits(tc: &TestCase) -> Vec<bool> {
    let mut edits = tc.draw(gs::vecs(gs::booleans()).min_size(1).max_size(4));
    if !edits.contains(&true) {
        let edited = tc.draw(gs::integers::<usize>().max_value(edits.len() - 1));
        edits[edited] = true;
    }
    edits
}

/// Whatever functions change, a script's split is the GUI's: the same
/// files, units, lines, hunk identities and fingerprints, touched
/// declarations and `Job::key`s cut with the ticket's title, which the
/// worktree's directory names. Only hunks carry a fingerprint.
#[hegel::test(test_cases = 12, suppress_health_check = [HealthCheck::TooSlow])]
fn split_changes_matches_the_guis_units_for_the_ticket(tc: hegel::TestCase) {
    let rust_edits = edits(&tc);
    let typescript_edits = edits(&tc);

    let fixture = Fixture::new(&rust_edits, &typescript_edits);
    let split = runtime().block_on(async {
        let server = test_support::sacrum(Sacrum::default()).await;
        let data = DataDir::new(false, false);
        run(
            &server,
            &data,
            &script(
                &fixture,
                "vtb::code::split_changes(#{ worktree: $WORKTREE })",
            ),
        )
        .await
    });

    let mut expected = crate_units(&fixture.root);
    let mut actual = split_units(&split);
    expected.sort_by_key(ToString::to_string);
    actual.sort_by_key(ToString::to_string);

    assert!(actual.iter().any(|unit| unit["kind"] == "hunk"));
    assert!(
        actual
            .iter()
            .all(|unit| (unit["kind"] == "hunk") == unit["fingerprint"].is_string())
    );
    assert_eq!(actual, expected);
    assert!(!split.to_string().contains(SECRET));
    assert!(
        split["files"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|file| file["units"].as_array().unwrap())
            .all(|unit| ["patch", "cut_short", "hints"]
                .iter()
                .all(|field| unit.get(field).is_none()))
    );
}

/// Asked for patches, every hunk carries the longest prefix of the GUI
/// walk's hunk text that fits the budget without splitting a character,
/// says whether it was cut short, and only hunks carry one.
#[hegel::test(test_cases = 12, suppress_health_check = [HealthCheck::TooSlow])]
fn split_changes_returns_byte_bounded_hunk_patches(tc: hegel::TestCase) {
    let max_patch_bytes = tc.draw(gs::integers::<usize>().min_value(1).max_value(159));

    let fixture = Fixture::new(&[true, false], &[false, true]);
    fixture.write(
        "src/lib.rs",
        &format!(
            "{}pub fn crab() -> &'static str {{\n    \"🦀🦀 é {SECRET}\"\n}}\n",
            rust(2, &[true, false])
        ),
    );
    let split = runtime().block_on(async {
            let server = test_support::sacrum(Sacrum::default()).await;
            let data = DataDir::new(false, false);
            run(
                &server,
                &data,
                &script(
                    &fixture,
                    &format!("vtb::code::split_changes(#{{ worktree: $WORKTREE, include_patches: true, max_patch_bytes: {max_patch_bytes} }})"),
                ),
            )
            .await
        });

    let walked = walk_hunks(&fixture.root);
    let hunks = hunk_units(&split);
    assert_eq!(hunks.len(), walked.len());

    for (_, unit) in &hunks {
        let id = unit["hunk"].as_str().unwrap();
        let full = &walked.iter().find(|(walk_id, _)| walk_id == id).unwrap().1;
        let patch = unit["patch"].as_str().unwrap();
        let cut_short = unit["cut_short"].as_bool().unwrap();

        assert!(full.starts_with(patch));
        assert!(patch.len() <= max_patch_bytes);
        assert_eq!(cut_short, patch.len() < full.len());
        if let Some(next) = full[patch.len()..].chars().next() {
            assert!(patch.len() + next.len_utf8() > max_patch_bytes);
        }
        assert!(unit["hints"].is_null());
    }

    assert!(
        split["files"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|file| file["units"].as_array().unwrap())
            .filter(|unit| unit["kind"] != "hunk")
            .all(|unit| unit.get("patch").is_none())
    );
}

/// Without patches a split never reads the `code-scores` artifact. With
/// them, each hunk's hints are what `Document::hints_among` reads for that
/// hunk from the artifact a score wrote, and the full default budget
/// keeps short hunks whole.
#[tokio::test(flavor = "multi_thread")]
async fn split_changes_patches_carry_classifier_hints() {
    let fixture = Fixture::new(&[true, false], &[false, true]);
    let sacrum = Sacrum::default();
    let server = test_support::sacrum(sacrum.clone()).await;
    let data = DataDir::new(true, true);
    data.serve(Behaviour::Answer);

    run(
        &server,
        &data,
        &script(
            &fixture,
            "vtb::code::split_changes(#{ worktree: $WORKTREE })",
        ),
    )
    .await;
    assert!(
        sacrum_requests(&server, "query GetArtifactByLogicalName(")
            .await
            .is_empty()
    );

    run(
        &server,
        &data,
        &script(&fixture, "vtb::code::score(#{ worktree: $WORKTREE })"),
    )
    .await;
    let split = run(
        &server,
        &data,
        &script(
            &fixture,
            "vtb::code::split_changes(#{ worktree: $WORKTREE, include_patches: true })",
        ),
    )
    .await;

    let document: Document = serde_json::from_value(sacrum.document().unwrap()).unwrap();
    let units = unit_refs(&fixture.root);

    let walked = walk_hunks(&fixture.root);
    let hunks = hunk_units(&split);
    assert!(!hunks.is_empty());
    assert!(
        hunks.iter().any(|(_, unit)| unit["hints"].is_string()),
        "{split}"
    );

    for (path, unit) in &hunks {
        let id = unit["hunk"].as_str().unwrap();

        assert_eq!(
            unit["hints"],
            json!(document.hints_among(&units, path, id)),
            "{id}"
        );
        assert_eq!(unit["cut_short"], false, "{id}");
        assert_eq!(
            unit["patch"].as_str(),
            walked
                .iter()
                .find(|(walk_id, _)| walk_id == id)
                .map(|(_, hunk)| hunk.as_str()),
        );
    }
}

/// The first score reads every unit; a rerun with every key stored asks
/// the scorer nothing; after an edit only the new keys are read, and the
/// artifact holds the whole comparison. Every submit is background
/// priority on the scorer that was already listening, and findings carry
/// catalog guidance without probabilities or contents.
#[tokio::test(flavor = "multi_thread")]
async fn score_reads_only_misses_and_returns_catalog_findings() {
    let fixture = Fixture::new(&[true, false], &[false, true]);
    let sacrum = Sacrum::default();
    let server = test_support::sacrum(sacrum.clone()).await;
    let data = DataDir::new(true, true);
    let (seen, _) = data.serve(Behaviour::Answer);
    let score = script(
        &fixture,
        "vtb::code::score(#{ worktree: $WORKTREE, limit: 200 })",
    );

    let first = run(&server, &data, &score).await;
    let split = run(
        &server,
        &data,
        &script(
            &fixture,
            "vtb::code::split_changes(#{ worktree: $WORKTREE })",
        ),
    )
    .await;
    let keys = |units: Vec<Value>| {
        let mut keys: Vec<String> = units
            .iter()
            .map(|unit| unit["key"].as_str().unwrap().to_owned())
            .collect();
        keys.sort();
        keys.dedup();
        keys
    };
    let all = keys(crate_units(&fixture.root));

    assert_eq!(first["complete"], true);
    assert_eq!(first["ticket"], TICKET);
    assert_eq!(seen.keys(), all);
    assert_eq!(sacrum.stored_keys(), all);

    seen.clear();
    let rerun = run(&server, &data, &score).await;
    assert_eq!(rerun["complete"], true);
    assert!(seen.keys().is_empty(), "rescored {:?}", seen.keys());

    let before = sacrum.stored_keys();
    fixture.write("src/lib.rs", &rust(3, &[true, true, true]));
    run(&server, &data, &score).await;
    let after = keys(crate_units(&fixture.root));
    let misses: Vec<String> = after
        .iter()
        .filter(|key| !before.contains(key))
        .cloned()
        .collect();

    assert!(!misses.is_empty());
    assert_eq!(seen.keys(), misses);
    let mut merged = before.clone();
    merged.extend(after.iter().cloned());
    merged.sort();
    merged.dedup();
    assert_eq!(sacrum.stored_keys(), merged);

    assert!(
        seen.priorities()
            .iter()
            .all(|priority| *priority == Priority::Background)
    );
    assert!(!data.started_a_scorer(), "a second scorer was started");

    let findings = first["findings"].as_array().unwrap();
    assert!(!findings.is_empty());
    for finding in findings {
        let mut fields: Vec<&str> = finding
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        fields.sort_unstable();
        let expected: &[&str] = if finding["kind"] == "hunk" {
            &[
                "guidance", "hunk", "key", "kind", "lines", "meaning", "path", "signal",
                "unit_key", "verify",
            ]
        } else {
            &[
                "guidance", "key", "kind", "lines", "meaning", "path", "signal", "unit_key",
                "verify",
            ]
        };
        assert_eq!(fields, expected);
        assert!(!finding["verify"].as_array().unwrap().is_empty());

        let unit = split_units(&split)
            .into_iter()
            .find(|unit| {
                unit["path"] == finding["path"]
                    && unit["kind"] == finding["kind"]
                    && unit["hunk"].as_str() == finding["hunk"].as_str()
                    && unit["start"] == finding["lines"]["start"]
                    && unit["end"] == finding["lines"]["end"]
            })
            .unwrap();
        assert_eq!(finding["unit_key"], unit["key"], "{finding}");
        assert!(
            sacrum.document().unwrap()["units"]
                .get(finding["unit_key"].as_str().unwrap())
                .is_some()
        );
    }
    assert!(first["preamble"].as_str().unwrap().contains("heuristics"));
    assert!(!first.to_string().contains(SECRET));
    assert!(!first.to_string().contains("\"heads\""));
}

/// `min_confidence` keeps only the strong signal and `paths` only the
/// TypeScript file; `limit` caps the list and counts the rest as omitted.
#[tokio::test(flavor = "multi_thread")]
async fn score_filters_findings_by_confidence_and_path() {
    let fixture = Fixture::new(&[true], &[true]);
    let server = test_support::sacrum(Sacrum::default()).await;
    let data = DataDir::new(true, true);
    data.serve(Behaviour::Answer);

    let filtered = run(
        &server,
        &data,
        &script(
            &fixture,
            r#"vtb::code::score(#{ worktree: $WORKTREE, min_confidence: 0.9, paths: ["web/"], limit: 200 })"#,
        ),
    )
    .await;
    let findings = filtered["findings"].as_array().unwrap();

    assert!(!findings.is_empty());
    assert_eq!(filtered["omitted"], 0);
    for finding in findings {
        assert_eq!(finding["path"], "web/app.ts");
        assert_eq!(finding["signal"]["id"], STRONG);
        assert_eq!(finding["signal"]["band"], "strong");
        assert_eq!(finding["signal"]["confidence"], 0.93);
    }

    let capped = run(
        &server,
        &data,
        &script(
            &fixture,
            "vtb::code::score(#{ worktree: $WORKTREE, limit: 1 })",
        ),
    )
    .await;
    assert_eq!(capped["findings"].as_array().unwrap().len(), 1);
    assert!(capped["omitted"].as_i64().unwrap() > 0);
    assert_eq!(capped["findings"][0]["signal"]["band"], "strong");
}

/// Cancelling while the scorer holds the job hangs up its connection (which
/// cancels the job on a real scorer), settles promptly as cancelled, and
/// writes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_waiting_score_hangs_up_and_writes_nothing() {
    let fixture = Fixture::new(&[true], &[true]);
    let server = test_support::sacrum(Sacrum::default()).await;
    let data = DataDir::new(true, true);
    let (seen, mut hang_ups) = data.serve(Behaviour::Hang);

    let attempt = admit(
        &server,
        &data,
        &script(&fixture, "vtb::code::score(#{ worktree: $WORKTREE })"),
    );
    tokio::time::timeout(LIMIT, async {
        while seen.keys().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("the scorer received a job");

    attempt.cancel();
    let settled = tokio::time::timeout(Duration::from_secs(5), attempt.settle())
        .await
        .expect("a cancelled score settles promptly");

    assert!(
        matches!(&settled, StepResult::Failed { error, .. } if error.contains("Cancelled")),
        "{settled:?}"
    );
    tokio::time::timeout(LIMIT, hang_ups.recv())
        .await
        .expect("the scorer saw the hang-up");
    assert_eq!(writes(&server).await, 0);
}

/// Without the installed program, without a model, or with a scorer that
/// speaks another protocol or scores with another model, `score` raises
/// `unavailable` naming the cause and writes nothing, while
/// `split_changes` still cuts units.
#[tokio::test(flavor = "multi_thread")]
async fn score_is_unavailable_without_a_usable_scorer_but_split_still_works() {
    let model_mismatch = || Rejection::ModelMismatch {
        job: "0".into(),
        expected: "other-model".into(),
        actual: pinned::version().into(),
    };
    let unsupported_version = || Rejection::UnsupportedVersion {
        found: 1,
        supported: 2,
    };
    let cases: [(&str, bool, bool, Option<Behaviour>, &str); 4] = [
        ("no program", false, true, None, "not installed"),
        ("no model", true, false, None, "model"),
        (
            "model mismatch",
            true,
            true,
            Some(Behaviour::Refuse(model_mismatch)),
            "model other-model",
        ),
        (
            "version",
            true,
            true,
            Some(Behaviour::Refuse(unsupported_version)),
            "protocol version",
        ),
    ];
    let fixture = Fixture::new(&[true], &[true]);

    for (case, program, model, behaviour, cause) in cases {
        let server = test_support::sacrum(Sacrum::default()).await;
        let data = DataDir::new(program, model);
        let seen = behaviour.map(|behaviour| data.serve(behaviour).0);

        let result = run(
            &server,
            &data,
            &script(
                &fixture,
                r#"
                let caught = ();
                try { vtb::code::score(#{ worktree: $WORKTREE }); } catch (error) { caught = error; }
                #{ error: caught, units: vtb::code::split_changes(#{ worktree: $WORKTREE }).files.map(|file| file.units.len()) }
                "#,
            ),
        )
        .await;

        assert_eq!(result["error"]["kind"], "unavailable", "{case}: {result}");
        assert_eq!(result["error"]["function"], "vtb::code::score", "{case}");
        let message = result["error"]["message"].as_str().unwrap();
        assert!(message.contains(cause), "{case}: {message}");
        assert!(
            result["units"]
                .as_array()
                .unwrap()
                .iter()
                .all(|count| count.as_i64() > Some(0)),
            "{case}"
        );
        assert_eq!(writes(&server).await, 0, "{case}");

        if seen.is_none() {
            assert!(!data.started_a_scorer(), "{case}: no unit may be submitted");
        }
    }
}

/// A Rhai string literal holding `text`.
fn rhai_string(text: &str) -> String {
    let mut literal = String::from('"');

    for character in text.chars() {
        match character {
            '"' | '\\' => {
                literal.push('\\');
                literal.push(character);
            }
            _ if character.is_control() => {
                literal.push_str(&format!("\\u{:04x}", u32::from(character)));
            }
            _ => literal.push(character),
        }
    }

    literal.push('"');
    literal
}

/// `vtb::code::fnv1a64` gives the digests the GUI's hash gave for the
/// shared fixture, surrogate pairs included, and refuses anything but a
/// string as `invalid`.
#[tokio::test(flavor = "multi_thread")]
async fn fnv1a64_hashes_text_as_the_gui_does() {
    const FIXTURE: &str = include_str!("../../../../worktree-changes/tests/fixtures/fnv1a64.json");
    let cases: Vec<(String, String)> = serde_json::from_str(FIXTURE).unwrap();
    let server = test_support::sacrum(Sacrum::default()).await;
    let data = DataDir::new(false, false);

    let texts: Vec<String> = cases.iter().map(|(text, _)| rhai_string(text)).collect();
    let digests = run(
        &server,
        &data,
        &format!(
            "[{}].map(|text| vtb::code::fnv1a64(text))",
            texts.join(", ")
        ),
    )
    .await;

    let expected: Vec<&str> = cases.iter().map(|(_, digest)| digest.as_str()).collect();
    assert_eq!(digests, json!(expected));

    for argument in ["42", "()", "[\"a\"]", "#{ text: \"a\" }"] {
        let call = format!("vtb::code::fnv1a64({argument})");
        let result = run(
            &server,
            &data,
            &format!(
                "let caught = (); try {{ {call}; }} catch (error) {{ caught = error; }} caught"
            ),
        )
        .await;

        assert_eq!(result["kind"], "invalid", "{call}: {result}");
    }
}

/// Bad options are refused before any read: unknown keys (including score
/// options on a split), a worktree that does not exist, a malformed ticket,
/// paths that are not relative to the worktree and out-of-range numbers.
#[tokio::test(flavor = "multi_thread")]
async fn invalid_options_are_refused_before_any_read() {
    let fixture = Fixture::new(&[true], &[true]);
    let server = test_support::sacrum(Sacrum::default()).await;
    let data = DataDir::new(true, true);

    for call in [
        "vtb::code::split_changes(#{ worktree: $WORKTREE, limit: 3 })",
        "vtb::code::split_changes(#{ worktree: \"/no/such/worktree\" })",
        "vtb::code::split_changes(#{ worktree: $WORKTREE, ticket: \"c6d9\" })",
        "vtb::code::score(#{ worktree: $WORKTREE, min_confidence: 1.5 })",
        "vtb::code::score(#{ worktree: $WORKTREE, limit: 0 })",
        "vtb::code::score(#{ worktree: $WORKTREE, paths: [\"\"] })",
        "vtb::code::split_changes(#{ worktree: $WORKTREE, paths: [\"/\"] })",
        "vtb::code::split_changes(#{ worktree: $WORKTREE, paths: [\"/etc\"] })",
        "vtb::code::split_changes(#{ worktree: $WORKTREE, paths: [\"./web\"] })",
        "vtb::code::split_changes(#{ worktree: $WORKTREE, paths: [\"web/../src\"] })",
        "vtb::code::score(#{ worktree: $WORKTREE, colour: \"red\" })",
        "vtb::code::score(#{ worktree: $WORKTREE, include_patches: true })",
        "vtb::code::split_changes(#{ worktree: $WORKTREE, include_patches: \"yes\" })",
        "vtb::code::split_changes(#{ worktree: $WORKTREE, include_patches: true, max_patch_bytes: 0 })",
        "vtb::code::split_changes(#{ worktree: $WORKTREE, include_patches: true, max_patch_bytes: 65537 })",
        "vtb::code::split_changes(#{ worktree: $WORKTREE, max_patch_bytes: 100 })",
    ] {
        let result = run(
            &server,
            &data,
            &script(
                &fixture,
                &format!(
                    "let caught = (); try {{ {call}; }} catch (error) {{ caught = error; }} caught"
                ),
            ),
        )
        .await;

        assert_eq!(result["kind"], "invalid", "{call}: {result}");
    }

    assert!(server.received_requests().await.unwrap().is_empty());
}

/// The documented self-review example runs as written in a ticket
/// worktree: it scores with every default, and falls back to the split
/// alone when scoring is unavailable.
#[tokio::test(flavor = "multi_thread")]
async fn the_documented_self_review_example_runs() {
    const DOC: &str =
        include_str!("../../../../../docs/agent-context/workflows/steps/execute/host-code.md");
    let example = DOC
        .split("## Example: self-review")
        .nth(1)
        .and_then(|section| section.split("```rhai\n").nth(1))
        .and_then(|rest| rest.split("```").next())
        .unwrap();
    let fixture = Fixture::new(&[true], &[true]);
    let server = test_support::sacrum(Sacrum::default()).await;

    for scorer in [true, false] {
        let data = DataDir::new(scorer, true);
        if scorer {
            data.serve(Behaviour::Answer);
        }

        let attempt = admit_in(&server, &data, example, fixture.root.clone());
        let settled = tokio::time::timeout(LIMIT, attempt.settle()).await.unwrap();
        let review = test_support::completed(settled, example);

        assert_eq!(review["units"].as_array().unwrap().len(), 2, "{review}");
        if scorer {
            assert!(
                !review["findings"].as_array().unwrap().is_empty(),
                "{review}"
            );
            assert!(review["note"].as_str().unwrap().contains("heuristics"));
        } else {
            assert!(
                review["note"]
                    .as_str()
                    .unwrap()
                    .starts_with("Scoring skipped")
            );
        }
    }
}

/// The documented patches example runs in a ticket worktree and returns
/// every hunk with its patch, without scoring first.
#[tokio::test(flavor = "multi_thread")]
async fn the_documented_patches_example_runs() {
    const DOC: &str = include_str!(
        "../../../../../docs/agent-context/workflows/steps/execute/host-code-patches.md"
    );
    let example = DOC
        .split("```rhai\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .unwrap();
    let fixture = Fixture::new(&[true], &[true]);
    let server = test_support::sacrum(Sacrum::default()).await;
    let data = DataDir::new(false, false);

    let attempt = admit_in(&server, &data, example, fixture.root.clone());
    let settled = tokio::time::timeout(LIMIT, attempt.settle()).await.unwrap();
    let files = test_support::completed(settled, example);

    let hunks: Vec<&Value> = files
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|file| file["hunks"].as_array().unwrap())
        .collect();
    assert_eq!(hunks.len(), walk_hunks(&fixture.root).len(), "{files}");
    assert!(hunks.iter().all(|hunk| {
        hunk["patch"]
            .as_str()
            .is_some_and(|patch| patch.starts_with("@@ "))
    }));
    assert!(hunks.iter().all(|hunk| hunk["hints"].is_null()));
}

/// The documented report into a review runs as written. Run again it makes
/// nothing new, also once code above a function moved it, and a file the
/// branch deletes does not get in the way.
#[tokio::test(flavor = "multi_thread")]
async fn the_documented_review_report_example_keeps_its_findings() {
    use crate::config::ProjectEntry;
    use crate::reviews::{EVENT_CAPACITY, ReviewService, Sessions};
    use vertebrae_chat_runtime::store::LocalChatStore;
    use vertebrae_chat_runtime::worktree_turns::WorktreeTurns;

    const DOC: &str =
        include_str!("../../../../../docs/agent-context/workflows/steps/execute/host-reviews.md");
    let example = DOC
        .split("```rhai\n")
        .nth(1)
        .and_then(|rest| rest.split("```").next())
        .unwrap();
    let (body, summary) = example.trim_end().rsplit_once("\n\n").unwrap();
    let returning = format!("{body}\n#{{ summary: {summary}, result: result }}");
    let fixture = Fixture::new(&[true, false], &[false, true]);
    std::fs::remove_file(fixture.root.join("web/app.ts")).unwrap();
    let server = test_support::sacrum(Sacrum::default()).await;
    let data = DataDir::new(true, true);
    data.serve(Behaviour::Answer);
    let project = ProjectEntry {
        slug: "vertebrae".into(),
        project_id: PROJECT.into(),
        path: fixture.path(),
    };
    let reviews = ReviewService::new(
        LocalChatStore::open(data.path().join("local-chat.db")).unwrap(),
        Arc::new(move |_| Some(project.clone())),
        Arc::new(|_, _| Box::pin(std::future::ready(None))),
        Sessions {
            end: Arc::new(|_| Box::pin(async {})),
            ask: Arc::new(|_| Box::pin(std::future::pending())),
            turns: WorktreeTurns::default(),
        },
        tokio::sync::broadcast::channel(EVENT_CAPACITY).0,
    );
    let report = async || {
        let installation = Installation::At(data.path().to_path_buf());
        let reviews = Arc::clone(&reviews);
        let worker = ScriptWorker::with_host_api(Arc::new(move |engine, host| {
            crate::script_host::register(engine, host, Some(&reviews), &Default::default());
            engine.register_static_module(
                NAMESPACE,
                super::module(host, installation.clone()).into(),
            );
        }));
        let attempt = admit_with(&worker, &server, &returning, fixture.root.clone());
        let settled = tokio::time::timeout(LIMIT, attempt.settle()).await.unwrap();
        test_support::completed(settled, &returning)
    };
    let keys = |value: &Value| -> Vec<String> { serde_json::from_value(value.clone()).unwrap() };

    let first = report().await;
    let created = keys(&first["result"]["created"]);
    let edited = format!("aposd_fn/{STRONG}:src/lib.rs:function_0");
    assert!(created.contains(&edited), "{created:?}");
    assert!(created.iter().any(|key| key.contains("web/app.ts")));
    assert_eq!(first["summary"]["opened"], created.len());

    let again = report().await;
    assert_eq!(again["summary"]["review"], first["summary"]["review"]);
    assert_eq!(keys(&again["result"]["updated"]).len(), created.len());

    let moved = format!("// one\n// two\n{}", rust(2, &[true, false]));
    fixture.write("src/lib.rs", &moved);
    let after = report().await;
    assert_eq!(keys(&after["result"]["created"]), [""; 0]);
    assert_eq!(keys(&after["result"]["withdrawn"]), [""; 0]);
    assert!(keys(&after["result"]["updated"]).contains(&edited));
}
