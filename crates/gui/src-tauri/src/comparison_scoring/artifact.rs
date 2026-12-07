use super::{ComparisonScore, ComparisonScoreKind};
use crate::commands::{require_active_ticket, AppState, CommandError, ReviewStoryPr};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet};
use vertebrae_code_scoring::Scores;
use vertebrae_core::{ArtifactLinkMetadata, GetArtifactByLogicalNameInput};

#[derive(Deserialize, specta::Type)]
pub struct ScoreTarget {
    pub ticket_id: String,
    pub pr: ReviewStoryPr,
}

fn address(ticket: &str, pr: &ReviewStoryPr) -> GetArtifactByLogicalNameInput {
    GetArtifactByLogicalNameInput::new(
        "task",
        ticket,
        format!("code-scores/{}/{}#{}", pr.owner, pr.repo, pr.number),
    )
}

#[derive(Default, Deserialize, Serialize)]
pub struct FileScores {
    #[serde(deserialize_with = "read_sha_index")]
    pub by_sha: BTreeMap<String, BTreeSet<String>>,
    pub hunks: BTreeMap<String, IndexedHunk>,
    pub units: Vec<UnitScore>,
}

// Version 1 stored one walk ID per digest. Version 2 preserves every matching ID.
fn read_sha_index<'de, D: serde::Deserializer<'de>>(
    input: D,
) -> Result<BTreeMap<String, BTreeSet<String>>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Ids {
        One(String),
        Many(BTreeSet<String>),
    }
    Ok(BTreeMap::<String, Ids>::deserialize(input)?
        .into_iter()
        .map(|(sha, ids)| {
            (
                sha,
                match ids {
                    Ids::One(id) => BTreeSet::from([id]),
                    Ids::Many(ids) => ids,
                },
            )
        })
        .collect())
}

#[derive(Deserialize, Serialize)]
pub struct IndexedHunk {
    pub hunk_sha: String,
    #[serde(flatten)]
    pub unit: UnitScore,
}

#[derive(Deserialize, Serialize)]
pub struct UnitScore {
    kind: ComparisonScoreKind,
    line: u32,
    end_line: u32,
    pub scores: Scores,
}

pub type Index = BTreeMap<String, FileScores>;

pub fn insert(index: &mut Index, row: ComparisonScore, identity: Option<(String, String)>) {
    let file = index.entry(row.path).or_default();
    let unit = UnitScore {
        kind: row.kind,
        line: row.line,
        end_line: row.end_line,
        scores: row.scores,
    };
    if let Some((id, hunk_sha)) = identity {
        file.by_sha
            .entry(hunk_sha.clone())
            .or_default()
            .insert(id.clone());
        file.hunks.insert(id, IndexedHunk { hunk_sha, unit });
    } else {
        file.units.push(unit);
    }
}

impl FileScores {
    pub fn hints(&self, id: &str) -> Option<String> {
        let row = &self.hunks.get(id)?.unit;
        let mut hints = Vec::new();
        for head in ["hunk_importance", "hunk_doing"] {
            if let Some((label, _)) = row
                .scores
                .heads
                .get(head)
                .and_then(|predictions| predictions.iter().max_by(|a, b| a.1.total_cmp(b.1)))
            {
                hints.push(format!("{head}={label}"));
            }
        }
        let mut probes = std::collections::BTreeSet::new();
        for unit in self.units.iter().filter(|u| {
            matches!(
                u.kind,
                ComparisonScoreKind::File | ComparisonScoreKind::Diff
            ) || matches!(u.kind, ComparisonScoreKind::Function)
                && u.line <= row.end_line
                && row.line <= u.end_line
        }) {
            probes.extend(unit.scores.signals().into_iter().map(|signal| signal.probe));
        }
        hints.extend(probes.into_iter().take(6).map(String::from));
        (!hints.is_empty()).then(|| hints.join(", "))
    }
}

#[derive(Serialize, Deserialize)]
struct Document {
    version: u8,
    base: String,
    head: String,
    scoring_sha: String,
    pr: ReviewStoryPr,
    files: Index,
}

pub async fn save(
    state: &AppState,
    target: ScoreTarget,
    base: String,
    head: String,
    files: Index,
) -> Result<(), CommandError> {
    let services = state.services.read().await;
    let service = services
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;
    let clients = state.sacrum_client.read().await;
    let client = clients
        .as_ref()
        .ok_or_else(CommandError::no_project_selected)?;
    require_active_ticket(
        service,
        client.project_id(),
        &target.ticket_id,
        "Comparison scores",
    )
    .await?;
    let key = address(&target.ticket_id, &target.pr);
    let doc = Document {
        version: 2,
        base,
        head,
        scoring_sha: crate::vertebrae_model::scoring_sha().into(),
        pr: target.pr,
        files,
    };
    let metadata = ArtifactLinkMetadata::new("code_scores", "json", "classifier", "raw")
        .with_extension("pr", json!(doc.pr))
        .with_extension("base", json!(doc.base))
        .with_extension("head", json!(doc.head))
        .with_extension("scoring_sha", json!(doc.scoring_sha));
    let body = serde_json::to_string(&doc).map_err(|e| CommandError {
        message: e.to_string(),
    })?;
    service
        .artifacts()
        .put_artifact_by_logical_name(
            key,
            format!(
                "code-scores-{}-{}-{}.json",
                doc.pr.owner, doc.pr.repo, doc.pr.number
            ),
            body,
            metadata,
        )
        .await?;
    Ok(())
}

pub async fn load(
    state: &AppState,
    ticket: &str,
    pr: &ReviewStoryPr,
    base: &str,
    head: &str,
) -> Option<Index> {
    let services = state.services.read().await;
    let artifact = services
        .as_ref()?
        .artifacts()
        .find_artifact_by_logical_name(address(ticket, pr))
        .await
        .inspect_err(
            |error| tracing::warn!(%error,%ticket,"Could not load comparison score artifact"),
        )
        .ok()??;
    decode(&artifact.body, pr, base, head)
}

fn decode(body: &str, pr: &ReviewStoryPr, base: &str, head: &str) -> Option<Index> {
    let doc: Document = serde_json::from_str(body)
        .inspect_err(|error| tracing::warn!(%error,"Malformed comparison score artifact"))
        .ok()?;
    let matches_pr = &doc.pr == pr;
    let matches_base = doc.base == base;
    let matches_head = doc.head == head;
    let matches_model = doc.scoring_sha == crate::vertebrae_model::scoring_sha();
    if !matches!(doc.version, 1 | 2)
        || !(matches_pr && matches_base && matches_head && matches_model)
    {
        tracing::debug!(
            version = doc.version,
            matches_pr,
            matches_base,
            matches_head,
            matches_model,
            "Skipping incompatible comparison score artifact"
        );
        return None;
    }
    Some(doc.files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::{generators as gs, TestCase};

    #[tokio::test]
    async fn replacing_a_ticket_snapshot_invalidates_its_previous_head() {
        use tauri::Manager;
        use vertebrae_sacrum_client::{GraphqlClient, SacrumConfig};
        let app = crate::commands::test_support::build_app_with_services();
        let state = app.state::<AppState>();
        *state.sacrum_client.write().await = Some(std::sync::Arc::new(GraphqlClient::new(
            SacrumConfig::new("http://localhost".into(), String::new(), "project".into()),
        )));
        let ticket = state
            .services
            .read()
            .await
            .as_ref()
            .unwrap()
            .tasks()
            .create_task(
                vertebrae_core::CreateTaskOptions::new("review")
                    .with_level(vertebrae_core::Level::Ticket),
            )
            .await
            .unwrap();
        let pr = ReviewStoryPr {
            owner: "owner".into(),
            repo: "repo".into(),
            number: 42,
        };
        for head in ["first", "second"] {
            let target = ScoreTarget {
                ticket_id: ticket.clone(),
                pr: pr.clone(),
            };
            save(&state, target, "base".into(), head.into(), Index::new())
                .await
                .unwrap();
            assert!(load(&state, &ticket, &pr, "base", head).await.is_some());
        }
        assert!(load(&state, &ticket, &pr, "base", "first").await.is_none());
        let services = state.services.read().await;
        let saved = services
            .as_ref()
            .unwrap()
            .artifacts()
            .list_task_artifacts(&ticket)
            .await
            .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(
            saved[0].logical_name.as_deref(),
            Some("code-scores/owner/repo#42")
        );
        let metadata = saved[0].metadata.as_ref().unwrap();
        assert_eq!(metadata.extensions["head"], "second");
    }

    #[hegel::test]
    fn only_a_matching_snapshot_supplies_hints(tc: TestCase) {
        let version = tc.draw(gs::integers::<u8>().min_value(1).max_value(3));
        let base_matches = tc.draw(gs::booleans());
        let head_matches = tc.draw(gs::booleans());
        let model_matches = tc.draw(gs::booleans());
        let prob = tc.draw(gs::integers::<u8>().min_value(0).max_value(10));
        let scores = |heads| json!({"heads":heads,"gguf_sha256":"model","ui_hidden_probes":["s10_7_duplicate_handlers"]});
        let pr = ReviewStoryPr {
            owner: "a".into(),
            repo: "b".into(),
            number: 1,
        };
        let fixture = json!({"version":version,"base":"b","head":"h","pr":pr,
            "scoring_sha":if model_matches {crate::vertebrae_model::scoring_sha()}else{"old"},
            "files":{"p":{"by_sha":{"digest":"p#1:1"},"hunks":{"p#1:1":{"hunk_sha":"digest","kind":"hunk","line":1,"end_line":2,
            "scores":scores(json!({"hunk_doing":{"plumbing":0.9,"logic":0.1}}))}},
            "units":[{"kind":"file","line":1,"end_line":10,"scores":scores(json!({"aposd_file":{
                "s5_2_shared_global_state":f32::from(prob)/10.0,
                "s4_4_interface_small_relative_to_functionality":f32::from(prob)/10.0,
                "s10_7_duplicate_handlers":1.0}}))}]}}});
        let files = decode(
            &fixture.to_string(),
            &pr,
            if base_matches { "b" } else { "old" },
            if head_matches { "h" } else { "old" },
        );
        assert_eq!(
            files.is_some(),
            matches!(version, 1 | 2) && base_matches && head_matches && model_matches
        );
        if let Some(files) = files {
            assert_eq!(files["p"].hints("missing"), None);
            // A smell fires when likely, a missing quality when unlikely.
            let mut expected = vec!["hunk_doing=plumbing"];
            if prob <= 5 {
                expected.push("s4_4_interface_small_relative_to_functionality");
            }
            if prob >= 5 {
                expected.push("s5_2_shared_global_state");
            }
            assert_eq!(files["p"].hints("p#1:1"), Some(expected.join(", ")));
        }
    }

    #[test]
    fn function_probes_require_overlap_and_are_capped_after_filtering() {
        let scores = |heads| json!({"heads":heads,"gguf_sha256":"model","ui_hidden_probes":[]});
        let function = |line, end_line, probes| json!({"kind":"function","line":line,"end_line":end_line,"scores":scores(probes)});
        let file:FileScores=serde_json::from_value(json!({
            "by_sha":{"sha":["id"]},"hunks":{"id":{"hunk_sha":"sha","kind":"hunk","line":10,"end_line":12,"scores":scores(json!({}))}},
            "units":[function(1,9,json!({"test_case_quality":{"tc_vacuous_assertion":1}})),
                     function(13,20,json!({"test_case_quality":{"tc_swallows_errors_in_test":1}})),
                     function(1,10,json!({"aposd_fn":{"s2_4_long_function_grown_over_time":1,"s6_8_many_edge_case_branches":1}})),
                     function(12,18,json!({"aposd_fn":{"s6_8_null_checks_for_absent_state":1,"s9_3_repeated_statement_sequences":1,
                         "s9_7_method_does_unrelated_tasks":1,"s10_1_verbose_try_blocks_obscure_logic":1,
                         "s18_2_generic_container_for_structured_data":1}}))]
        })).unwrap();
        assert_eq!(
            file.hints("id").as_deref(),
            Some("s10_1_verbose_try_blocks_obscure_logic, s18_2_generic_container_for_structured_data, \
                  s2_4_long_function_grown_over_time, s6_8_many_edge_case_branches, \
                  s6_8_null_checks_for_absent_state, s9_3_repeated_statement_sequences")
        );
    }

    #[hegel::test]
    fn saved_hunks_match_the_wire_index(tc: TestCase) {
        let count = tc.draw(gs::integers::<u32>().min_value(1).max_value(25));
        let mut files = Index::new();
        for line in 1..=count {
            let path = format!("f{}", line % 3);
            let id = format!("{path}#{line}:{line}");
            let digest = format!("{:064x}", line % 2);
            insert(
                &mut files,
                ComparisonScore::new(
                    path,
                    ComparisonScoreKind::Hunk,
                    line,
                    line,
                    Scores {
                        gguf_sha256: "model".into(),
                        heads: Default::default(),
                        ui_hidden_probes: vec![],
                    },
                ),
                Some((id, digest)),
            );
        }
        let wire = json!(files);
        for line in 1..=count {
            let path = format!("f{}", line % 3);
            let file = &wire[&path];
            let digest = format!("{:064x}", line % 2);
            let id = format!("{path}#{line}:{line}");
            let expected: BTreeSet<_> = (1..=count)
                .filter(|n| n % 3 == line % 3 && n % 2 == line % 2)
                .map(|n| format!("{path}#{n}:{n}"))
                .collect();
            assert_eq!(file["by_sha"][&digest], json!(expected));
            assert_eq!(
                file["hunks"][&id],
                json!({"kind":"hunk","line":line,"end_line":line,"hunk_sha":digest,"scores":{"gguf_sha256":"model","heads":{},"ui_hidden_probes":[]}})
            );
        }
    }
}
