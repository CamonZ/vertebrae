use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
};

mod support;
use async_trait::async_trait;
use hegel::{generators as gs, TestCase};
use support::repos::{git, write};
use vertebrae_code_scoring::{Outcome, Scores};
use vertebrae_core::{
    Artifact, ArtifactId, ArtifactService, CreateArtifactInput, GetArtifactByLogicalNameInput, Id,
    ServiceError, ServiceResult, TaskId, UpdateArtifactInput,
};
use vertebrae_worktree_changes::{
    comparison::{load_comparison, ComparisonEndpoint, ComparisonRequest, WorktreeChanges},
    scores::{score, Document, PullRequest, Run, RunError, Scored, Store, LOGICAL_NAME},
    units::units,
};

#[derive(Default)]
struct Artifacts {
    entries: Mutex<BTreeMap<(String, String, String), Artifact>>,
    writes: AtomicUsize,
}

impl Artifacts {
    fn write_count(&self) -> usize {
        self.writes.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ArtifactService for Artifacts {
    async fn create_artifact(&self, input: CreateArtifactInput) -> ServiceResult<Artifact> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        let mut artifacts = self.entries.lock().unwrap();
        let key = (
            input.subject_type.unwrap(),
            input.subject_id.unwrap(),
            input.logical_name.unwrap(),
        );
        if artifacts.contains_key(&key) {
            return Err(ServiceError::ValidationFailed {
                message: "duplicate logical name".into(),
            });
        }
        let mut artifact = Artifact::new(
            Id::fixture(&format!("a{}", artifacts.len())),
            Id::fixture("project"),
            input.filename,
            input.body,
        );
        artifact.logical_name = Some(key.2.clone());
        artifact.metadata = input.metadata;
        artifacts.insert(key, artifact.clone());
        Ok(artifact)
    }

    async fn list_artifacts(&self) -> ServiceResult<Vec<Artifact>> {
        Ok(self.entries.lock().unwrap().values().cloned().collect())
    }

    async fn list_task_artifacts(&self, task_id: TaskId) -> ServiceResult<Vec<Artifact>> {
        Ok(self
            .entries
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.1 == task_id.to_string())
            .map(|(_, a)| a.clone())
            .collect())
    }

    async fn get_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact> {
        self.entries
            .lock()
            .unwrap()
            .values()
            .find(|a| a.id == id)
            .cloned()
            .ok_or_else(|| ServiceError::artifact_not_found(id))
    }

    async fn get_artifact_by_logical_name(
        &self,
        input: GetArtifactByLogicalNameInput,
    ) -> ServiceResult<Artifact> {
        let key = (input.subject_type, input.subject_id, input.logical_name);
        self.entries
            .lock()
            .unwrap()
            .get(&key)
            .cloned()
            .ok_or_else(|| ServiceError::artifact_not_found(&key.2))
    }

    async fn update_artifact(
        &self,
        id: ArtifactId,
        input: UpdateArtifactInput,
    ) -> ServiceResult<Artifact> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        let mut artifacts = self.entries.lock().unwrap();
        let artifact = artifacts
            .values_mut()
            .find(|a| a.id == id)
            .ok_or_else(|| ServiceError::artifact_not_found(id))?;
        if let Some(filename) = input.filename {
            artifact.filename = filename;
        }
        if let Some(body) = input.body {
            artifact.body = body;
        }
        if let Some(metadata) = input.metadata {
            artifact.metadata = Some(metadata);
        }
        Ok(artifact.clone())
    }

    async fn delete_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact> {
        Err(ServiceError::artifact_not_found(id))
    }
}

const TASK: &str = "task-1";

fn source(preamble_lines: usize, constants: &[u32]) -> String {
    let mut out = String::new();
    for line in 0..preamble_lines {
        out.push_str(&format!("const PAD_{line}: u32 = {line};\n"));
    }
    if preamble_lines > 0 {
        out.push('\n');
    }
    for (i, c) in constants.iter().enumerate() {
        out.push_str(&format!(
            "pub fn f{i}(x: u32) -> u32 {{\n    let y = x + {c};\n    y * 2\n}}\n\n"
        ));
    }
    out
}

fn fake(key: &str) -> Scores {
    serde_json::from_value(serde_json::json!({
        "gguf_sha256": "fake",
        "heads": {"probe": {key: 1.0}},
        "ui_hidden_probes": []
    }))
    .unwrap()
}

fn load_worktree(root: &Path) -> WorktreeChanges {
    load_comparison(
        root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Ref("main".into())),
            target: ComparisonEndpoint::WorkingTree,
            merge_base: false,
        },
    )
    .unwrap()
}

fn load_pr(root: &Path) -> WorktreeChanges {
    load_comparison(
        root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Ref("main".into())),
            target: ComparisonEndpoint::Ref("pr-head".into()),
            merge_base: false,
        },
    )
    .unwrap()
}

fn has_cache_dir(dir: &Path) -> bool {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .any(|entry| {
            entry.file_name() == "comparison-scores"
                || (entry.path().is_dir() && has_cache_dir(&entry.path()))
        })
}

fn init_repo(root: &Path) -> (usize, Vec<u32>) {
    let constants = vec![1, 2, 3];
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.email", "scores@example.com"]);
    git(root, &["config", "user.name", "Scores"]);
    write(root, "src/lib.rs", source(0, &constants));
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "base"]);

    git(root, &["checkout", "-q", "-b", "pr-head"]);
    let pr_constants = vec![10, 2, 30];
    write(root, "src/lib.rs", source(0, &pr_constants));
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "pr"]);

    (0, pr_constants)
}

#[hegel::test(test_cases = 20)]
fn score_store_merges_incrementally_across_edits_cancellations_and_comparisons(tc: TestCase) {
    let home = tempfile::tempdir().unwrap();
    std::env::set_var("HOME", home.path());
    std::env::set_var("XDG_DATA_HOME", home.path());

    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (mut preamble_lines, mut constants) = init_repo(root);

    let artifacts = Artifacts::default();
    let gui_store = Store {
        artifacts: &artifacts,
        task: TASK,
    };
    let daemon_store = Store {
        artifacts: &artifacts,
        task: TASK,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let pr = PullRequest {
        owner: "acme".into(),
        repo: "app".into(),
        number: 42,
    };

    let mut reference: HashMap<String, Scores> = HashMap::new();
    let steps = tc.draw(gs::integers::<usize>().min_value(2).max_value(7));

    for _ in 0..steps {
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(4)) {
            0 => {}
            1 => {
                preamble_lines = tc.draw(gs::integers::<usize>().min_value(0).max_value(4));
                write(root, "src/lib.rs", source(preamble_lines, &constants));
            }
            2 => {
                let index = tc.draw(
                    gs::integers::<usize>()
                        .min_value(0)
                        .max_value(constants.len()),
                );
                let value = tc.draw(gs::integers::<u32>().min_value(0).max_value(5));
                match constants.get_mut(index) {
                    Some(constant) => *constant = value,
                    None => constants.push(value),
                }
                write(root, "src/lib.rs", source(preamble_lines, &constants));
            }
            3 => {
                let mut stored = artifacts.entries.lock().unwrap();
                if let Some(artifact) = stored.values_mut().next() {
                    let mut document: Document = serde_json::from_str(&artifact.body).unwrap();
                    document.model = "an-earlier-model".into();
                    artifact.body = serde_json::to_string(&document).unwrap();
                }
                reference.clear();
            }
            _ => {
                let changes = load_worktree(root);
                let writes_before = artifacts.write_count();
                let emitted = Mutex::new(0usize);
                let scored = Scored::new(&changes.comparison, None, root.display().to_string());
                let run = Run {
                    root: root.to_owned(),
                    comparison: changes.comparison,
                    files: changes.files,
                    title: String::new(),
                    scored,
                };
                runtime.block_on(async {
                    score(
                        run,
                        None,
                        |job| {
                            let key = job.key();
                            async move {
                                Ok::<_, std::convert::Infallible>(Outcome::Scored(fake(&key)))
                            }
                        },
                        |_| {
                            *emitted.lock().unwrap() += 1;
                            Ok(())
                        },
                    )
                    .await
                    .unwrap()
                });
                assert_eq!(artifacts.write_count(), writes_before);
                assert!(*emitted.lock().unwrap() > 0);
                continue;
            }
        }

        let is_pr = tc.draw(gs::booleans());
        let use_daemon = !is_pr && tc.draw(gs::booleans());
        let cancel_at = tc.draw(gs::integers::<usize>().min_value(0).max_value(8));
        let unavailable_at = tc.draw(gs::integers::<usize>().min_value(0).max_value(8));

        let changes = if is_pr {
            load_pr(root)
        } else {
            load_worktree(root)
        };
        let scored = Scored::new(
            &changes.comparison,
            is_pr.then(|| pr.clone()),
            root.display().to_string(),
        );
        let run = Run {
            root: root.to_owned(),
            comparison: changes.comparison,
            files: changes.files,
            title: "Score the task".into(),
            scored,
        };

        let store = if use_daemon {
            &daemon_store
        } else {
            &gui_store
        };
        let called = Mutex::new(Vec::new());
        let finished_new = Mutex::new(Vec::new());
        let emitted = AtomicUsize::new(0);
        let model_calls = AtomicUsize::new(0);

        let result = runtime.block_on(score(
            run,
            Some(store),
            |job| {
                let key = job.key();
                let call_index = model_calls.fetch_add(1, Ordering::SeqCst);
                called.lock().unwrap().push(key.clone());
                let unavailable = unavailable_at > 0 && call_index + 1 == unavailable_at;
                async move {
                    if unavailable {
                        Ok::<_, std::convert::Infallible>(Outcome::Unavailable("busy".into()))
                    } else {
                        Ok(Outcome::Scored(fake(&key)))
                    }
                }
            },
            |unit| {
                let seen = emitted.fetch_add(1, Ordering::SeqCst);
                if cancel_at > 0 && seen >= cancel_at {
                    return Err("cancelled".into());
                }
                if !reference.contains_key(&unit.key) {
                    finished_new.lock().unwrap().push(unit.key.clone());
                }
                Ok(())
            },
        ));

        let called = called.into_inner().unwrap();
        for key in &called {
            assert!(
                !reference.contains_key(key),
                "scorer was called for already stored key {key}"
            );
        }
        let unique_calls: BTreeSet<_> = called.iter().cloned().collect();
        assert_eq!(unique_calls.len(), called.len());

        let finished_new = finished_new.into_inner().unwrap();
        for key in &finished_new {
            reference.insert(key.clone(), fake(key));
        }

        if let Err(err) = result {
            assert!(matches!(err, RunError::Stopped(_)));
        }

        let loaded = runtime.block_on(store.load()).unwrap();
        if !reference.is_empty() {
            let document = loaded.expect("finished units must remain stored");
            assert_eq!(document.model, vertebrae_code_scoring::pinned::version());
            for (key, expected_scores) in &reference {
                assert_eq!(document.units.get(key), Some(expected_scores));
            }
            let stored = artifacts.entries.lock().unwrap();
            let [((subject, task, name), artifact)] = stored.iter().collect::<Vec<_>>()[..] else {
                panic!("one artifact per task, found {}", stored.len());
            };
            assert_eq!(
                (subject.as_str(), task.as_str(), name.as_str()),
                ("task", TASK, LOGICAL_NAME)
            );
            assert!(!artifact.body.contains("x + "), "stored source text");
        }
    }

    assert!(!has_cache_dir(home.path()) && !has_cache_dir(root));
}

#[hegel::test(test_cases = 15)]
fn cancelling_after_n_units_preserves_them_and_restarts_score_only_the_rest(tc: TestCase) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let (_, _) = init_repo(root);

    let changes = load_worktree(root);
    let all_keys: BTreeSet<String> = changes
        .files
        .iter()
        .flat_map(|change| units(root, &changes.comparison, change, "Task").unwrap())
        .map(|unit| unit.job.key())
        .collect();
    let cancel_after = tc.draw(
        gs::integers::<usize>()
            .min_value(0)
            .max_value(all_keys.len()),
    );

    let artifacts = Artifacts::default();
    let store = Store {
        artifacts: &artifacts,
        task: TASK,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let first_scored = Mutex::new(BTreeSet::new());
    let seen = AtomicUsize::new(0);
    let first_run = Run {
        root: root.to_owned(),
        scored: Scored::new(&changes.comparison, None, root.display().to_string()),
        comparison: changes.comparison,
        files: changes.files,
        title: "Task".into(),
    };

    let _ = runtime.block_on(score(
        first_run,
        Some(&store),
        |job| {
            let key = job.key();
            async move { Ok::<_, std::convert::Infallible>(Outcome::Scored(fake(&key))) }
        },
        |unit| {
            let index = seen.fetch_add(1, Ordering::SeqCst);
            if index >= cancel_after {
                return Err("cancelled".into());
            }
            first_scored.lock().unwrap().insert(unit.key.clone());
            Ok(())
        },
    ));

    let persisted = first_scored.into_inner().unwrap();
    let doc = runtime.block_on(store.load()).unwrap();
    if persisted.is_empty() {
        assert!(doc.is_none());
    } else {
        let doc = doc.unwrap();
        for key in &persisted {
            assert!(doc.units.contains_key(key));
        }
    }

    let second_calls = Mutex::new(BTreeSet::new());
    let changes_again = load_worktree(root);
    let second_run = Run {
        root: root.to_owned(),
        scored: Scored::new(&changes_again.comparison, None, root.display().to_string()),
        comparison: changes_again.comparison,
        files: changes_again.files,
        title: "Task".into(),
    };
    let summary = runtime
        .block_on(score(
            second_run,
            Some(&store),
            |job| {
                let key = job.key();
                second_calls.lock().unwrap().insert(key.clone());
                async move { Ok::<_, std::convert::Infallible>(Outcome::Scored(fake(&key))) }
            },
            |_| Ok(()),
        ))
        .unwrap();

    assert!(summary.complete);
    let expected_remaining: BTreeSet<String> = all_keys.difference(&persisted).cloned().collect();
    assert_eq!(second_calls.into_inner().unwrap(), expected_remaining);

    let final_doc = runtime.block_on(store.load()).unwrap().unwrap();
    assert_eq!(
        final_doc.units.keys().cloned().collect::<BTreeSet<_>>(),
        all_keys
    );
}

#[tokio::test]
async fn two_interleaved_writers_never_lose_each_others_units() {
    let artifacts = Artifacts::default();
    let gui_store = Store {
        artifacts: &artifacts,
        task: "shared-task",
    };
    let daemon_store = Store {
        artifacts: &artifacts,
        task: "shared-task",
    };

    let gui_writer = async {
        for i in 0..10 {
            let key = format!("gui-{i}");
            gui_store
                .merge(&[(key.clone(), fake(&key))], None)
                .await
                .unwrap();
            tokio::task::yield_now().await;
        }
    };

    let daemon_writer = async {
        for i in 0..10 {
            let key = format!("daemon-{i}");
            daemon_store
                .merge(&[(key.clone(), fake(&key))], None)
                .await
                .unwrap();
            tokio::task::yield_now().await;
        }
    };

    tokio::join!(gui_writer, daemon_writer);

    let doc = gui_store.load().await.unwrap().unwrap();
    assert_eq!(doc.units.len(), 20);
    for i in 0..10 {
        assert_eq!(
            doc.units.get(&format!("gui-{i}")),
            Some(&fake(&format!("gui-{i}")))
        );
        assert_eq!(
            doc.units.get(&format!("daemon-{i}")),
            Some(&fake(&format!("daemon-{i}")))
        );
    }
}
