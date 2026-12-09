//! The ticket's score artifact against a reference map of key → scores,
//! over generated sequences of rescores, edits and model changes:
//!
//! - a rescore of an unchanged worktree makes no model calls;
//! - an edit rescores only units whose key changed;
//! - a model version change invalidates every entry;
//! - the artifact is the only store: nothing is written under
//!   `comparison-scores`, and it lives at `code-scores` on the ticket.
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::Path,
    sync::Mutex,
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
    scores::{score, Document, Run, RunOutcome, Scored, Store, LOGICAL_NAME},
    units::units,
};

/// Artifacts by (subject type, subject, logical name).
#[derive(Default)]
struct Artifacts(Mutex<BTreeMap<(String, String, String), Artifact>>);

#[async_trait]
impl ArtifactService for Artifacts {
    async fn create_artifact(&self, input: CreateArtifactInput) -> ServiceResult<Artifact> {
        let mut artifacts = self.0.lock().unwrap();
        let mut artifact = Artifact::new(
            Id::fixture(&format!("a{}", artifacts.len())),
            Id::fixture("project"),
            input.filename,
            input.body,
        );
        artifact.logical_name = input.logical_name.clone();
        artifact.metadata = input.metadata;
        let key = (
            input.subject_type.unwrap(),
            input.subject_id.unwrap(),
            input.logical_name.unwrap(),
        );
        artifacts.insert(key, artifact.clone());
        Ok(artifact)
    }
    async fn list_artifacts(&self) -> ServiceResult<Vec<Artifact>> {
        Ok(self.0.lock().unwrap().values().cloned().collect())
    }
    async fn list_task_artifacts(&self, task_id: TaskId) -> ServiceResult<Vec<Artifact>> {
        Ok(self
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|(k, _)| k.1 == task_id.to_string())
            .map(|(_, a)| a.clone())
            .collect())
    }
    async fn get_artifact(&self, id: ArtifactId) -> ServiceResult<Artifact> {
        self.0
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
        self.0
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
        let mut artifacts = self.0.lock().unwrap();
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

const TICKET: &str = "ticket-1";

fn source(constants: &[u32]) -> String {
    constants
        .iter()
        .enumerate()
        .map(|(i, c)| {
            format!("pub fn f{i}(x: u32) -> u32 {{\n    let y = x + {c};\n    y * 2\n}}\n\n")
        })
        .collect()
}

/// A model that reads each key's scores from the key itself, counting calls.
fn fake(key: &str) -> Scores {
    serde_json::from_value(serde_json::json!({
        "gguf_sha256": "fake", "heads": {"probe": {key: 1.0}}, "ui_hidden_probes": []
    }))
    .unwrap()
}

fn load(root: &Path) -> WorktreeChanges {
    load_comparison(
        root,
        ComparisonRequest {
            base: Some(ComparisonEndpoint::Ref("HEAD".into())),
            target: ComparisonEndpoint::WorkingTree,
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

#[hegel::test(test_cases = 20)]
fn the_ticket_artifact_reuses_scores_by_key(tc: TestCase) {
    let home = tempfile::tempdir().unwrap();
    // Any data directory a run could reach lives here.
    std::env::set_var("HOME", home.path());
    std::env::set_var("XDG_DATA_HOME", home.path());
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut constants: Vec<u32> = vec![1, 2, 3];
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.email", "scores@example.com"]);
    git(root, &["config", "user.name", "Scores"]);
    write(root, "src/lib.rs", source(&constants));
    git(root, &["add", "."]);
    git(root, &["commit", "-q", "-m", "base"]);
    constants[0] = 10;
    write(root, "src/lib.rs", source(&constants));

    let artifacts = Artifacts::default();
    let store = Store {
        artifacts: &artifacts,
        ticket: TICKET,
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reference: HashMap<String, Scores> = HashMap::new();
    let steps = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    for _ in 0..steps {
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(2)) {
            0 => {}
            1 => {
                let index = tc.draw(
                    gs::integers::<usize>()
                        .min_value(0)
                        .max_value(constants.len()),
                );
                let value = tc.draw(gs::integers::<u32>().min_value(0).max_value(4));
                match constants.get_mut(index) {
                    Some(constant) => *constant = value,
                    None => constants.push(value),
                }
                write(root, "src/lib.rs", source(&constants));
            }
            _ => {
                // The stored entries came from another model.
                let mut stored = artifacts.0.lock().unwrap();
                if let Some(artifact) = stored.values_mut().next() {
                    let mut document: Document = serde_json::from_str(&artifact.body).unwrap();
                    document.model = "an-earlier-model".into();
                    artifact.body = serde_json::to_string(&document).unwrap();
                }
                reference.clear();
            }
        }
        let changes = load(root);
        let current: BTreeSet<String> = changes
            .files
            .iter()
            .flat_map(|change| {
                units(root, &changes.comparison, change, "Score the ticket").unwrap()
            })
            .map(|unit| unit.job.key())
            .collect();
        let expected: BTreeSet<String> = current
            .iter()
            .filter(|key| !reference.contains_key(*key))
            .cloned()
            .collect();

        let calls = Mutex::new(Vec::new());
        let emitted = Mutex::new(0usize);
        let scored = Scored::new(&changes.comparison, None, root.display().to_string());
        let run = Run {
            root: root.to_owned(),
            comparison: changes.comparison,
            files: changes.files,
            title: "Score the ticket".into(),
            scored: scored.clone(),
        };
        let units = runtime.block_on(async {
            let previous = store.load().await.unwrap();
            let outcome = score(
                run,
                previous.as_ref(),
                |job| {
                    let key = job.key();
                    calls.lock().unwrap().push(key.clone());
                    async move { Ok::<_, std::convert::Infallible>(Outcome::Scored(fake(&key))) }
                },
                |_| {
                    *emitted.lock().unwrap() += 1;
                    Ok(())
                },
            )
            .await
            .unwrap();
            let RunOutcome::Complete(document) = outcome else {
                panic!("every unit is scored: {outcome:?}");
            };
            store.save(&document).await.unwrap();
            document.units.len()
        });
        let calls = calls.into_inner().unwrap();
        assert_eq!(calls.len(), expected.len(), "each missing key is read once");
        assert_eq!(calls.into_iter().collect::<BTreeSet<_>>(), expected);
        assert_eq!(emitted.into_inner().unwrap(), units);

        reference.retain(|key, _| current.contains(key));
        for key in &expected {
            reference.insert(key.clone(), fake(key));
        }
        let stored = artifacts.0.lock().unwrap();
        let [((subject, ticket, name), artifact)] = stored.iter().collect::<Vec<_>>()[..] else {
            panic!("one artifact per ticket, found {}", stored.len());
        };
        assert_eq!(
            (subject.as_str(), ticket.as_str(), name.as_str()),
            ("task", TICKET, LOGICAL_NAME)
        );
        let document: Document = serde_json::from_str(&artifact.body).unwrap();
        assert_eq!(document.scored, scored);
        assert_eq!(document.model, vertebrae_code_scoring::pinned::version());
        assert_eq!(
            document
                .units
                .iter()
                .map(|u| u.key.clone())
                .collect::<BTreeSet<_>>(),
            current
        );
        for unit in &document.units {
            assert_eq!(unit.scores, reference[&unit.key]);
        }
        // Units only: no hunk text or file contents.
        assert!(!artifact.body.contains("x + "), "stored source text");
    }
    assert!(!has_cache_dir(home.path()) && !has_cache_dir(root));
}
