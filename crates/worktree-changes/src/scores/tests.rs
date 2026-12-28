use super::*;
use hegel::{generators as gs, TestCase};
use serde_json::Value;

fn scores_value(heads: Value) -> Scores {
    serde_json::from_value(json!({
        "heads": heads,
        "gguf_sha256": "model",
        "ui_hidden_probes": ["s10_7_duplicate_handlers"]
    }))
    .unwrap()
}

fn pr_document(entries: Vec<(&str, UnitScope, (u32, u32), Value)>) -> Document {
    let mut units = BTreeMap::new();
    let mut refs = Vec::new();

    for (index, (path, scope, (start, end), heads)) in entries.into_iter().enumerate() {
        let key = format!("k-{index}");
        units.insert(key.clone(), scores_value(heads));
        refs.push(UnitRef {
            path: path.to_owned(),
            scope,
            lines: LineSpan { start, end },
            key,
        });
    }

    Document {
        version: VERSION,
        model: pinned::version().to_owned(),
        units,
        pull_request: Some(PullRequestScores {
            pr: PullRequest {
                owner: "o".into(),
                repo: "r".into(),
                number: 1,
            },
            base: "b".into(),
            head: "h".into(),
            units: refs,
        }),
    }
}

#[hegel::test]
fn hints_belong_to_the_hunk_and_its_file(tc: TestCase) {
    let prob = f32::from(tc.draw(gs::integers::<u8>().min_value(0).max_value(10))) / 10.0;
    let probes = json!({
        "aposd_file": {
            "s5_2_shared_global_state": prob,
            "s4_4_interface_small_relative_to_functionality": prob,
            "s10_7_duplicate_handlers": 1.0
        }
    });

    let document = pr_document(vec![
        (
            "p",
            UnitScope::Hunk { id: "p#1:1".into() },
            (1, 2),
            json!({"hunk_doing": {"plumbing": 0.9, "logic": 0.1}}),
        ),
        ("p", UnitScope::File, (1, 10), probes),
        (
            "q",
            UnitScope::Diff,
            (1, 10),
            json!({"aposd_file": {"s9_7_method_does_unrelated_tasks": 1.0}}),
        ),
    ]);

    assert_eq!(document.hints("p", "missing"), None);
    assert_eq!(document.hints("q", "p#1:1"), None);

    let mut expected = vec!["hunk_doing=plumbing"];
    if prob <= 0.5 {
        expected.push("s4_4_interface_small_relative_to_functionality");
    }
    if prob >= 0.5 {
        expected.push("s5_2_shared_global_state");
    }
    assert_eq!(document.hints("p", "p#1:1"), Some(expected.join(", ")));
}

#[test]
fn function_probes_require_overlap_and_are_capped_after_filtering() {
    let document = pr_document(vec![
        (
            "p",
            UnitScope::Hunk { id: "id".into() },
            (10, 12),
            json!({}),
        ),
        (
            "p",
            UnitScope::Function,
            (1, 9),
            json!({"test_case_quality": {"tc_vacuous_assertion": 1}}),
        ),
        (
            "p",
            UnitScope::Function,
            (13, 20),
            json!({"test_case_quality": {"tc_swallows_errors_in_test": 1}}),
        ),
        (
            "p",
            UnitScope::Function,
            (1, 10),
            json!({"aposd_fn": {"s2_4_long_function_grown_over_time": 1, "s6_8_many_edge_case_branches": 1}}),
        ),
        (
            "p",
            UnitScope::Function,
            (12, 18),
            json!({
                "aposd_fn": {
                    "s6_8_null_checks_for_absent_state": 1,
                    "s9_3_repeated_statement_sequences": 1,
                    "s9_7_method_does_unrelated_tasks": 1,
                    "s10_1_verbose_try_blocks_obscure_logic": 1,
                    "s18_2_generic_container_for_structured_data": 1
                }
            }),
        ),
    ]);

    assert_eq!(
        document.hints("p", "id").as_deref(),
        Some(
            "s10_1_verbose_try_blocks_obscure_logic, s18_2_generic_container_for_structured_data, \
              s2_4_long_function_grown_over_time, s6_8_many_edge_case_branches, \
              s6_8_null_checks_for_absent_state, s9_3_repeated_statement_sequences"
        )
    );
}

#[test]
fn hints_among_a_working_tree_split_read_what_a_pr_snapshot_reads() {
    let document = pr_document(vec![
        (
            "p",
            UnitScope::Hunk { id: "p#1:1".into() },
            (1, 2),
            json!({"hunk_importance": {"high": 0.8, "low": 0.2}}),
        ),
        (
            "p",
            UnitScope::Diff,
            (1, 10),
            json!({"aposd_file": {"s5_2_shared_global_state": 1.0}}),
        ),
    ]);
    let units = document.pull_request.clone().unwrap().units;
    let working_tree = Document {
        pull_request: None,
        ..document.clone()
    };

    assert_eq!(working_tree.hints("p", "p#1:1"), None);
    assert_eq!(
        working_tree.hints_among(&units, "p", "p#1:1"),
        document.hints("p", "p#1:1")
    );
    assert_eq!(
        working_tree.hints_among(&units, "p", "p#1:1").as_deref(),
        Some("hunk_importance=high, s5_2_shared_global_state")
    );
    assert_eq!(working_tree.hints_among(&[], "p", "p#1:1"), None);
}

#[hegel::test]
fn only_a_committed_pr_run_is_that_pr(tc: TestCase) {
    let working_tree = tc.draw(gs::booleans());
    let named = tc.draw(gs::booleans());
    let pr = PullRequest {
        owner: "o".into(),
        repo: "r".into(),
        number: 7,
    };
    let comparison = ComparisonSnapshot {
        base_commit: "base".into(),
        selected_base_commit: "base".into(),
        target_commit: "head".into(),
        working_tree,
        merge_base: false,
    };

    let scored = Scored::new(&comparison, named.then(|| pr.clone()), "/w".into());
    let published = named && !working_tree;
    assert_eq!(scored.is_pull_request(&pr, "base", "head"), published);

    let other = PullRequest {
        number: 8,
        ..pr.clone()
    };
    assert!(!scored.is_pull_request(&other, "base", "head"));
    assert!(!scored.is_pull_request(&pr, "base", "other"));
    assert!(!scored.is_pull_request(&pr, "other", "head"));

    let expected = match (working_tree, named) {
        (true, _) => ScoredTarget::WorkingTree {
            head: "head".into(),
        },
        (false, true) => ScoredTarget::PullRequest {
            pr,
            head: "head".into(),
        },
        (false, false) => ScoredTarget::Commit {
            head: "head".into(),
        },
    };
    assert_eq!(scored.target, expected);

    let stored: Scored = serde_json::from_value(serde_json::to_value(&scored).unwrap()).unwrap();
    assert_eq!(stored, scored);
}

#[derive(Default)]
struct RecordingStore {
    entries: StdMutex<BTreeMap<(String, String, String), vertebrae_core::Artifact>>,
    merges: StdMutex<Vec<usize>>,
    update_metadata_flags: StdMutex<Vec<bool>>,
}

#[async_trait::async_trait]
impl ArtifactStore for RecordingStore {
    async fn create_artifact(
        &self,
        input: CreateArtifactInput,
    ) -> ServiceResult<vertebrae_core::Artifact> {
        let mut entries = self.entries.lock().unwrap();
        let key = (
            input.subject_type.unwrap(),
            input.subject_id.unwrap(),
            input.logical_name.unwrap(),
        );
        let doc: Document = serde_json::from_str(&input.body).unwrap();
        self.merges.lock().unwrap().push(doc.units.len());

        let mut artifact = vertebrae_core::Artifact::new(
            vertebrae_core::Id::fixture(&format!("a{}", entries.len())),
            vertebrae_core::Id::fixture("project"),
            input.filename,
            input.body,
        );
        artifact.logical_name = Some(key.2.clone());
        artifact.metadata = input.metadata;
        entries.insert(key, artifact.clone());
        Ok(artifact)
    }

    async fn find_artifact_by_logical_name(
        &self,
        input: GetArtifactByLogicalNameInput,
    ) -> ServiceResult<Option<vertebrae_core::Artifact>> {
        let key = (input.subject_type, input.subject_id, input.logical_name);
        Ok(self.entries.lock().unwrap().get(&key).cloned())
    }

    async fn update_artifact(
        &self,
        id: vertebrae_core::ArtifactId,
        input: UpdateArtifactInput,
    ) -> ServiceResult<vertebrae_core::Artifact> {
        self.update_metadata_flags
            .lock()
            .unwrap()
            .push(input.metadata.is_some());

        let mut entries = self.entries.lock().unwrap();
        let artifact = entries
            .values_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| ServiceError::artifact_not_found(id))?;

        if let Some(filename) = input.filename {
            artifact.filename = filename;
        }
        if let Some(body) = input.body {
            let doc: Document = serde_json::from_str(&body).unwrap();
            self.merges.lock().unwrap().push(doc.units.len());
            artifact.body = body;
        }
        if let Some(metadata) = input.metadata {
            artifact.metadata = Some(metadata);
        }
        Ok(artifact.clone())
    }
}

fn synthetic_unit(index: usize) -> UnitScore {
    UnitScore {
        path: format!("src/f{}.rs", index % 3),
        scope: UnitScope::Hunk {
            id: format!("h-{index}"),
        },
        lines: LineSpan {
            start: index as u32 + 1,
            end: index as u32 + 2,
        },
        name: String::new(),
        key: format!("unit-{index}"),
        scores: scores_value(json!({"hunk_importance": {"high": 0.9}})),
    }
}

#[hegel::test(test_cases = 40)]
fn score_batch_flushes_by_count_interval_and_completion_matching_oracle(tc: TestCase) {
    let max_units = tc.draw(gs::integers::<usize>().min_value(1).max_value(6));
    let max_interval_ms = tc.draw(gs::integers::<u64>().min_value(10).max_value(200));
    let step_count = tc.draw(gs::integers::<usize>().min_value(0).max_value(20));
    let deltas: Vec<u64> = (0..step_count)
        .map(|_| tc.draw(gs::integers::<u64>().min_value(0).max_value(120)))
        .collect();
    let cancel_early = tc.draw(gs::booleans());

    let artifacts = RecordingStore::default();
    let store = Store {
        artifacts: &artifacts,
        task: "task-batch",
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let policy = BatchPolicy {
        max_units,
        max_interval: Duration::from_millis(max_interval_ms),
    };
    let origin = Instant::now();
    let mut elapsed_ms = 0u64;
    let mut batch = ScoreBatch::new(Some(&store), None, false, policy);

    let mut oracle_flushes = Vec::new();
    let mut oracle_pending = 0usize;
    let mut oracle_opened_at: Option<u64> = None;
    let mut oracle_persisted = 0usize;

    runtime.block_on(async {
        for (index, delta) in deltas.iter().enumerate() {
            elapsed_ms += *delta;
            let now = origin + Duration::from_millis(elapsed_ms);
            let unit = synthetic_unit(index);

            batch.record_unit(&unit, now);
            oracle_pending += 1;
            oracle_opened_at.get_or_insert(elapsed_ms);

            let oracle_due = oracle_pending >= max_units
                || oracle_opened_at.is_some_and(|start| elapsed_ms - start >= max_interval_ms);
            assert_eq!(batch.should_flush(now), oracle_due);

            if batch.should_flush(now) {
                batch.flush().await.unwrap();
                oracle_persisted += oracle_pending;
                oracle_flushes.push(oracle_persisted);
                oracle_pending = 0;
                oracle_opened_at = None;
            }
        }

        if cancel_early {
            batch.flush_on_stop().await;
        } else {
            batch.flush().await.unwrap();
        }

        if oracle_pending > 0 {
            oracle_persisted += oracle_pending;
            oracle_flushes.push(oracle_persisted);
        }
    });

    assert_eq!(*artifacts.merges.lock().unwrap(), oracle_flushes);

    let loaded = runtime.block_on(store.load()).unwrap();
    if step_count == 0 {
        assert!(loaded.is_none());
    } else {
        let doc = loaded.unwrap();
        assert_eq!(doc.units.len(), step_count);
    }

    let update_flags = artifacts.update_metadata_flags.lock().unwrap();
    assert!(update_flags.iter().all(|sent| !*sent));
}

#[hegel::test(test_cases = 20)]
fn update_existing_sends_metadata_only_when_it_changes(tc: TestCase) {
    let initial_state = tc.draw(gs::integers::<u8>().min_value(0).max_value(3));
    let artifacts = RecordingStore::default();
    let store = Store {
        artifacts: &artifacts,
        task: "task-meta",
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();

    let first = synthetic_unit(0);
    let second = synthetic_unit(1);
    let third = synthetic_unit(2);

    runtime.block_on(async {
        store
            .merge(&[(first.key.clone(), first.scores.clone())], None)
            .await
            .unwrap();

        {
            let mut entries = artifacts.entries.lock().unwrap();
            let entry = entries.values_mut().next().unwrap();
            match initial_state {
                0 => {}
                1 => {
                    entry.metadata = None;
                }
                2 => {
                    entry.metadata = Some(
                        ArtifactLinkMetadata::new("code_scores", "json", "classifier", "raw")
                            .with_extension("model", json!("older-model")),
                    );
                }
                _ => {
                    entry.metadata = Some(
                        ArtifactLinkMetadata::new("code_scores", "json", "classifier", "rendered")
                            .with_extension("model", json!(pinned::version())),
                    );
                }
            }
        }

        store
            .merge(&[(second.key.clone(), second.scores.clone())], None)
            .await
            .unwrap();
        store
            .merge(&[(third.key.clone(), third.scores.clone())], None)
            .await
            .unwrap();
    });

    let flags = artifacts.update_metadata_flags.lock().unwrap().clone();
    assert_eq!(flags, vec![initial_state != 0, false]);

    let entries = artifacts.entries.lock().unwrap();
    let stored = entries.values().next().unwrap();
    let expected = ArtifactLinkMetadata::new("code_scores", "json", "classifier", "raw")
        .with_extension("model", json!(pinned::version()));
    assert_eq!(stored.metadata.as_ref(), Some(&expected));
}
