//! Score the snapshot already displayed by Changes. Each caller owns its job and channel.
pub(crate) mod artifact;
use crate::local_chat::{
    change_sides, changes::ComparisonSnapshot, code_intelligence, worktree_files::FileBody,
};
use crate::vertebrae_model::VertebraeModel;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Mutex,
};
use tauri::{ipc::Channel, AppHandle, Manager};
use tokio_util::sync::CancellationToken;
use vertebrae_code_scoring::{HunkLines, Job, Outcome, Scorer, Scores, Signal, Source};
use vertebrae_syntax::{
    code_blocks::code_blocks,
    intelligence::{Budget, CodeIntelligence, EmbeddedProvider, MemorySnapshot, Snapshot},
    semantic::{DeclarationKind, LineSpan, SemanticOutcome},
};

#[derive(Default)]
pub struct Jobs(Mutex<HashMap<String, CancellationToken>>);

impl Jobs {
    fn entries(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancellationToken>> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }

    fn register(&self, id: &str) -> CancellationToken {
        let token = CancellationToken::new();
        self.entries().insert(id.to_owned(), token.clone());
        token
    }

    fn cancel(&self, id: &str) {
        if let Some(token) = self.entries().get(id) {
            token.cancel();
        }
    }

    async fn run(
        &self,
        id: &str,
        token: CancellationToken,
        work: impl std::future::Future<Output = Result<(), String>>,
    ) {
        tokio::select! {
            biased;
            _ = token.cancelled() => {},
            result = work => {
                if let Err(error) = result { tracing::warn!(%error, "comparison scoring stopped"); }
            }
        }
        self.entries().remove(id);
    }
}

#[derive(Clone, Copy, Deserialize, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ComparisonScoreKind {
    Hunk,
    Diff,
    Block,
    Function,
    File,
}

#[derive(Deserialize, specta::Type)]
pub struct ScoreFile {
    path: String,
    old_path: Option<String>,
    patch: String,
    pieces: Vec<String>,
}

#[derive(Clone, Serialize, specta::Type)]
pub struct ComparisonScore {
    path: String,
    kind: ComparisonScoreKind,
    line: u32,
    end_line: u32,
    /// The review signals `scores` fire, strongest first.
    signals: Vec<Signal>,
    scores: Scores,
}

impl ComparisonScore {
    pub(super) fn new(
        path: String,
        kind: ComparisonScoreKind,
        line: u32,
        end_line: u32,
        scores: Scores,
    ) -> Self {
        Self {
            path,
            kind,
            line,
            end_line,
            signals: scores.signals(),
            scores,
        }
    }
}

struct Candidate {
    kind: ComparisonScoreKind,
    line: u32,
    end_line: u32,
    identity: Option<(String, String)>,
    job: Job,
}

fn range(token: &str) -> Option<(u32, Option<LineSpan>)> {
    let range = token.get(1..)?;
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    let start: u32 = start.parse().ok()?;
    let count: u32 = count.parse().ok()?;
    Some((
        start,
        count.checked_sub(1).map(|offset| LineSpan {
            start,
            end: start.saturating_add(offset),
        }),
    ))
}

fn candidates(
    root: &Path,
    comparison: &ComparisonSnapshot,
    file: &ScoreFile,
    title: &str,
) -> Result<Vec<Candidate>, String> {
    let path = &file.path;
    let sides = change_sides::load(root, comparison, path, file.old_path.as_deref(), true)
        .map_err(|e| e.to_string())?;
    // A test file is read with the production file it tests, from the same revision.
    let target = || {
        let target = change_sides::target_snapshot(comparison);
        code_intelligence::open_snapshot(root, &target).ok()
    };
    Ok(units_for_sides(file, title, sides, target))
}

fn units_for_sides(
    file: &ScoreFile,
    title: &str,
    sides: change_sides::ChangeSides,
    target: impl FnOnce() -> Option<Box<dyn Snapshot>>,
) -> Vec<Candidate> {
    let path = &file.path;
    let declarations = match &sides.semantic {
        Some(SemanticOutcome::Semantic { declarations, .. }) => declarations.as_slice(),
        _ => &[],
    };
    // Deleted files are read as empty; binary ones only through their hunks.
    let present = matches!(&sides.new, FileBody::Text { .. });
    let after = match sides.new {
        FileBody::Text { contents, .. } => Some(contents),
        FileBody::Missing => Some(String::new()),
        _ => None,
    };
    let mut source = Source::new(path.clone(), after.clone().unwrap_or_default());
    source.find_subject(
        target,
        code_intelligence::embedded(),
        &code_intelligence::budget(),
    );
    let mut units = Vec::new();
    let mut push = |kind, line, end_line, identity, job: Option<Job>| {
        if let Some(job) = job {
            units.push(Candidate {
                kind,
                line,
                end_line,
                identity,
                job,
            })
        }
    };

    let patches = if file.pieces.is_empty() {
        std::slice::from_ref(&file.patch)
    } else {
        &file.pieces
    };
    let mut changed_ranges = Vec::new();
    for patch in patches {
        let starts: Vec<_> = patch
            .match_indices("@@ -")
            .filter(|(i, _)| *i == 0 || patch.as_bytes()[i - 1] == b'\n')
            .map(|(i, _)| i)
            .collect();
        for (index, start) in starts.iter().enumerate() {
            let raw = &patch[*start..starts.get(index + 1).copied().unwrap_or(patch.len())];
            let mut fields = raw.split_whitespace().skip(1);
            if let Some(((old_line, old), (new_line, new))) = fields
                .next()
                .and_then(range)
                .zip(fields.next().and_then(range))
            {
                changed_ranges.extend(new);
                push(
                    ComparisonScoreKind::Hunk,
                    if new.is_some() { new_line } else { old_line },
                    new.or(old).map_or(old_line, |span| span.end),
                    Some((
                        // Matches walkSteps.ts: path#newStart:oldStart, including empty sides.
                        format!(
                            "{path}#{}:{}",
                            new_line.saturating_add(u32::from(new.is_none())),
                            old_line.saturating_add(u32::from(old.is_none()))
                        ),
                        format!("{:x}", Sha256::digest(raw)),
                    )),
                    Some(source.hunk(title.into(), declarations, HunkLines { old, new }, raw)),
                );
            }
        }
    }

    let Some(after) = after else {
        return units;
    };
    let line_count = after.lines().count().max(1) as u32;
    push(
        ComparisonScoreKind::Diff,
        1,
        line_count,
        None,
        source.diff(file.patch.clone()),
    );

    if !changed_ranges.is_empty() {
        let changed = |span: &LineSpan| {
            changed_ranges
                .iter()
                .any(|range| span.overlaps(range.start, range.end))
        };

        for span in code_blocks(path, &after).unwrap_or_default() {
            if changed(&span) {
                push(
                    ComparisonScoreKind::Block,
                    span.start,
                    span.end,
                    None,
                    source.block(span),
                );
            }
        }

        let snapshot: MemorySnapshot = [(path.clone(), after.clone())].into_iter().collect();
        let mut functions: Vec<LineSpan> = EmbeddedProvider::new()
            .definitions(&snapshot, path, &Budget::default())
            .map(|answer| answer.items)
            .unwrap_or_default()
            .into_iter()
            .filter(|symbol| {
                matches!(
                    symbol.kind,
                    DeclarationKind::Function | DeclarationKind::Method
                )
            })
            .map(|symbol| symbol.span)
            .collect();
        // Test cases that are not declarations (`it(…)`, ExUnit `test`) are
        // functions too; those around a declared function are that function.
        let cases = source.test_cases().iter().filter(|case| {
            !functions
                .iter()
                .any(|f| case.contains(f.start) && case.contains(f.end))
        });
        functions.extend(cases.copied().collect::<Vec<_>>());
        functions.sort();
        for span in functions.into_iter().filter(changed) {
            push(
                ComparisonScoreKind::Function,
                span.start,
                span.end,
                None,
                source.function(span),
            );
        }
    }

    if present {
        push(
            ComparisonScoreKind::File,
            1,
            line_count,
            None,
            source.file(),
        );
    }

    units
}

#[tauri::command]
#[specta::specta]
pub async fn start_comparison_scoring(
    app: AppHandle,
    worktree_path: String,
    comparison: ComparisonSnapshot,
    files: Vec<ScoreFile>,
    title: String,
    results: Channel<ComparisonScore>,
    target: Option<artifact::ScoreTarget>,
) -> Result<Option<String>, String> {
    let Some(directory) = app.state::<VertebraeModel>().ready_directory().await else {
        return Ok(None);
    };
    if let Some(target) = &target {
        target.pr.validate().map_err(|e| e.message)?;
    }
    let cache = vertebrae_installer::data_dir()
        .map_err(|e| e.to_string())?
        .join("comparison-scores")
        .join(crate::vertebrae_model::scoring_sha());
    let id = uuid::Uuid::new_v4().to_string();
    let token = app.state::<Jobs>().register(&id);
    let job = id.clone();
    tauri::async_runtime::spawn(async move {
        let base = comparison.selected_base_commit.clone();
        let head = comparison.target_commit.clone();
        let job_input = ComparisonJob {
            directory,
            cache,
            worktree_path,
            comparison,
            files,
            title,
            results,
        };
        let scorer = app.state::<Scorer>();
        app.state::<Jobs>()
            .run(&job, token, async {
                let index = job_input.run(&scorer, target.is_some()).await?;
                if let Some(target) = target {
                    artifact::save(
                        &app.state::<crate::commands::AppState>(),
                        target,
                        base,
                        head,
                        index,
                    )
                    .await
                    .map_err(|e| e.message)?;
                }
                Ok(())
            })
            .await;
    });
    Ok(Some(id))
}

struct ComparisonJob {
    directory: PathBuf,
    cache: PathBuf,
    worktree_path: String,
    comparison: ComparisonSnapshot,
    files: Vec<ScoreFile>,
    title: String,
    results: Channel<ComparisonScore>,
}

impl ComparisonJob {
    async fn run(self, scorer: &Scorer, persist: bool) -> Result<artifact::Index, String> {
        let Self {
            directory,
            cache,
            worktree_path,
            comparison,
            files,
            title,
            results,
        } = self;
        let comparison = std::sync::Arc::new(comparison);
        tokio::fs::create_dir_all(&cache)
            .await
            .map_err(|e| e.to_string())?;
        // One file of misses may wait while the scorer works on the previous file.
        // Hits stream straight to the view, even while inference is running.
        let (sender, mut receiver) = tokio::sync::mpsc::channel(1);
        let index = Mutex::new(artifact::Index::new());
        let emit = |row: ComparisonScore, identity| {
            if persist {
                artifact::insert(&mut index.lock().unwrap(), row.clone(), identity);
            }
            results.send(row).map_err(|e| e.to_string())
        };
        let prepare = async {
            let mut complete = true;
            for file in files {
                let snapshot = comparison.clone();
                let root = PathBuf::from(&worktree_path);
                let title = title.clone();
                let path = file.path.clone();
                let units = tokio::task::spawn_blocking(move || {
                    candidates(&root, &snapshot, &file, &title)
                })
                .await
                .map_err(|e| e.to_string())?;
                let units = match units {
                    Ok(u) => u,
                    Err(e) => {
                        complete = false;
                        tracing::warn!(%path,%e,"could not prepare comparison scores");
                        continue;
                    }
                };
                let mut misses = Vec::new();
                for candidate in units {
                    let entry = cache_entry(&cache, &candidate.job);
                    if let Some(scores) = read(&entry).await {
                        emit(
                            ComparisonScore::new(
                                path.clone(),
                                candidate.kind,
                                candidate.line,
                                candidate.end_line,
                                scores,
                            ),
                            candidate.identity,
                        )?;
                    } else {
                        misses.push((entry, candidate));
                    }
                }
                if !misses.is_empty() {
                    sender
                        .send((path, misses))
                        .await
                        .map_err(|_| "scorer stopped".to_string())?;
                }
            }
            drop(sender);
            Ok::<bool, String>(complete)
        };
        let infer = async {
            let mut complete = true;
            while let Some((path, misses)) = receiver.recv().await {
                for (entry, candidate) in misses {
                    let (kind, line, end_line) =
                        (candidate.kind, candidate.line, candidate.end_line);
                    let Some(scores) =
                        cached_score(entry, scorer.score(Some(directory.clone()), candidate.job))
                            .await?
                    else {
                        complete = false;
                        continue;
                    };
                    emit(
                        ComparisonScore::new(path.clone(), kind, line, end_line, scores),
                        candidate.identity,
                    )?;
                }
            }
            Ok::<bool, String>(complete)
        };
        let (prepared, scored) = tokio::try_join!(prepare, infer)?;
        if persist && !(prepared && scored) {
            return Err(
                "Comparison scoring was incomplete; keeping the previous score artifact".into(),
            );
        }
        Ok(index.into_inner().unwrap())
    }
}

fn cache_entry(cache: &Path, job: &Job) -> PathBuf {
    cache.join(job.key())
}

/// Poll inference only on a miss, including when another unit populated
/// this entry after this comparison's initial cache pass.
async fn cached_score(
    entry: PathBuf,
    inference: impl std::future::Future<Output = Outcome>,
) -> Result<Option<Scores>, String> {
    if let Some(hit) = read(&entry).await {
        return Ok(Some(hit));
    }
    let Outcome::Scored(scores) = inference.await else {
        return Ok(None);
    };
    let bytes = serde_json::to_vec(&scores).map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || crate::private_file::replace(&entry, &bytes))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    Ok(Some(scores))
}

async fn read(path: &Path) -> Option<Scores> {
    serde_json::from_slice(&tokio::fs::read(path).await.ok()?).ok()
}

#[tauri::command]
#[specta::specta]
pub async fn stop_comparison_scoring(app: AppHandle, id: String) {
    app.state::<Jobs>().cancel(&id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::{generators as gs, TestCase};
    use std::collections::BTreeSet;
    use vertebrae_code_scoring::Unit;

    #[tokio::test]
    async fn cancelling_a_registered_job_drops_pending_units_and_retires_only_that_job() {
        let jobs = Jobs::default();
        let token = jobs.register("current");
        let other = jobs.register("other");
        let (started, running) = tokio::sync::oneshot::channel();
        let (release, barrier) = tokio::sync::oneshot::channel::<()>();
        let mut completed = Vec::new();
        let work = async {
            completed.push(1);
            started.send(()).unwrap();
            barrier.await.unwrap();
            completed.push(2);
            Ok(())
        };
        let cancel = async {
            running.await.unwrap();
            jobs.cancel("current");
        };
        tokio::join!(jobs.run("current", token, work), cancel);
        assert!(release.send(()).is_err());
        assert_eq!(completed, [1]);
        assert!(!jobs.entries().contains_key("current"));
        assert!(jobs.entries().contains_key("other"));
        assert!(!other.is_cancelled());
    }

    #[tokio::test]
    #[ignore = "requires VERTEBRAE_CODE_SCORING_MODEL_DIR"]
    async fn comparison_reopens_from_disk_with_the_backbone_removed() {
        use crate::local_chat::changes::{load_comparison, ComparisonEndpoint, ComparisonRequest};
        use tauri::ipc::InvokeResponseBody;
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("repo");
        let repo = git2::Repository::init(&root).unwrap();
        let tree = repo
            .find_tree(repo.index().unwrap().write_tree().unwrap())
            .unwrap();
        let author = git2::Signature::now("Test", "test@example.org").unwrap();
        let head = repo
            .commit(Some("HEAD"), &author, &author, "base", &tree, &[])
            .unwrap();
        std::fs::write(root.join("counter.rs"), "fn count() -> usize { 42 }\n").unwrap();
        let model = PathBuf::from(std::env::var("VERTEBRAE_CODE_SCORING_MODEL_DIR").unwrap());
        let mut first = Vec::new();
        for directory in [model, temp.path().join("missing")] {
            let comparison = load_comparison(
                &root,
                ComparisonRequest {
                    base: Some(ComparisonEndpoint::Ref(head.to_string())),
                    target: ComparisonEndpoint::WorkingTree,
                    merge_base: false,
                },
            )
            .unwrap();
            let files = comparison
                .files
                .into_iter()
                .map(|f| ScoreFile {
                    path: f.path,
                    old_path: f.old_path,
                    patch: f.patch,
                    pieces: vec![],
                })
                .collect();
            let (send, receive) = std::sync::mpsc::channel();
            let results = Channel::new(move |body| {
                let InvokeResponseBody::Json(json) = body else {
                    panic!("expected a JSON score")
                };
                send.send(serde_json::from_str::<serde_json::Value>(&json).unwrap())
                    .unwrap();
                Ok(())
            });
            let scorer = Scorer::default();
            let index = ComparisonJob {
                directory,
                cache: temp.path().join("scores"),
                worktree_path: root.display().to_string(),
                comparison: comparison.comparison,
                files,
                title: "Count".into(),
                results,
            }
            .run(&scorer, true)
            .await;

            scorer.shutdown();
            let index = index.unwrap();
            let mut observed: Vec<_> = receive.try_iter().collect();
            observed.sort_by(|a, b| a["kind"].as_str().cmp(&b["kind"].as_str()));
            assert_eq!(
                observed
                    .iter()
                    .map(|s| s["kind"].as_str().unwrap())
                    .collect::<Vec<_>>(),
                ["block", "diff", "file", "function", "hunk"]
            );
            let artifact: serde_json::Value =
                serde_json::from_slice(&serde_json::to_vec(&index).unwrap()).unwrap();
            let record = &artifact["counter.rs"]["hunks"]["counter.rs#1:1"];
            assert_eq!(record["scores"], observed.last().unwrap()["scores"]);
            let digest = record["hunk_sha"].as_str().unwrap();
            assert_eq!(
                artifact["counter.rs"]["by_sha"][digest],
                serde_json::json!(["counter.rs#1:1"])
            );
            assert!(!artifact.to_string().contains("fn count()"));
            assert_eq!(index["counter.rs"].units.len(), 4);
            if first.is_empty() {
                first = observed;
            } else {
                assert_eq!(observed, first);
            }
        }
    }

    #[hegel::test]
    fn eager_candidates_match_changed_hunk_lines(tc: TestCase) {
        let count = tc.draw(gs::integers::<usize>().min_value(4).max_value(15));
        let body = tc.draw(gs::integers::<usize>().min_value(10).max_value(80));
        let changed_method = tc.draw(gs::integers::<usize>().max_value(count - 1));
        let deletion_only = tc.draw(gs::booleans());

        let mut source = String::from("impl Counter {\n");
        let mut functions = Vec::new();
        for index in 0..count {
            let code = format!(
                "    fn method_{index}(&self) {{\n{}    }}\n",
                "        let _ = self;\n".repeat(body)
            );
            source.push_str(&code);
            functions.push(code);
        }
        source.push_str("}\n");

        // A one-line hunk inside one method, or an empty after range at that position.
        let line = 3 + changed_method * (body + 2);
        let raw = if deletion_only {
            format!("@@ -{line} +{line},0 @@ section\n-        // removed\n")
        } else {
            format!("@@ -{line} +{line} @@ section\n-        // old\n+        let _ = self;\n")
        };
        let patch = format!("--- a/counter.rs\n+++ b/counter.rs\n{raw}");
        let pieces = if tc.draw(gs::booleans()) {
            vec![patch.clone()]
        } else {
            vec![]
        };
        let file = ScoreFile {
            path: "counter.rs".into(),
            old_path: None,
            patch,
            pieces,
        };
        let sides = change_sides::ChangeSides {
            old: FileBody::Missing,
            new: FileBody::Text {
                contents: source.clone(),
                revision: "new".into(),
            },
            semantic: None,
        };

        // Take the syntax provider's complete partition and select blocks by
        // membership in their enumerated source lines.
        let expected_blocks: Vec<_> = code_blocks(&file.path, &source)
            .unwrap()
            .into_iter()
            .filter(|span| !deletion_only && (span.start..=span.end).any(|n| n as usize == line))
            .map(|span| (span.start, span.end))
            .collect();

        let mut actual_blocks = Vec::new();
        let mut actual_functions = Vec::new();
        let lines: Vec<_> = source.split_inclusive('\n').collect();
        let (mut files, mut diffs, mut hunks) = (0, 0, 0);

        for candidate in units_for_sides(&file, "Counter", sides, || None) {
            if let Unit::Block(code) | Unit::Function(code) = candidate.job.unit() {
                let displayed = &lines[candidate.line as usize - 1..candidate.end_line as usize];
                assert_eq!(&displayed.concat(), code);
            }

            match candidate.job.unit().clone() {
                Unit::Function(code) => actual_functions.push(code),
                Unit::Block(_) => actual_blocks.push((candidate.line, candidate.end_line)),
                Unit::File(code) => {
                    files += 1;
                    assert_eq!(code, source);
                }
                Unit::Diff { after, diff } => {
                    diffs += 1;
                    assert_eq!(after, source);
                    assert_eq!(diff, file.patch);
                }
                Unit::Hunk { title, text, .. } => {
                    hunks += 1;
                    assert_eq!(title, "Counter");
                    assert_eq!(text, raw);
                }
                Unit::TestPair { .. } => panic!("unexpected test pair"),
            }
        }

        assert_eq!((files, diffs, hunks), (1, 1, 1));
        assert_eq!(actual_blocks, expected_blocks);
        let expected_functions = if deletion_only {
            &functions[..0]
        } else {
            &functions[changed_method..=changed_method]
        };
        assert_eq!(actual_functions, expected_functions);
    }

    // An independent oracle counts distinct (model, path, kind, text)
    // tuples: each routes and prompts differently. A fresh reader must
    // recover the full first result for each.
    #[hegel::test]
    fn disk_hits_match_distinct_inputs(tc: TestCase) {
        let dir = tempfile::tempdir().unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut seen = BTreeSet::new();
        for _ in 0..tc.draw(gs::integers::<usize>().min_value(2).max_value(18)) {
            let model = if tc.draw(gs::booleans()) { "a" } else { "b" };
            let path = if tc.draw(gs::booleans()) {
                "src/a.rs"
            } else {
                "lib/a.ex"
            };
            let file = tc.draw(gs::booleans());
            let text = tc.draw(gs::integers::<u8>().max_value(2)).to_string();
            let fresh = seen.insert((model, path, file, text.clone()));
            let source = Source::new(path, text);
            let job = if file {
                source.file()
            } else {
                source.block(LineSpan { start: 1, end: 1 })
            };
            let cache = dir.path().join(model);
            std::fs::create_dir_all(&cache).unwrap();
            let entry = cache_entry(&cache, &job.unwrap());
            let mut polled = false;
            let scores = runtime
                .block_on(cached_score(entry, async {
                    polled = true;
                    Outcome::Scored(Scores {
                        gguf_sha256: model.into(),
                        heads: Default::default(),
                        ui_hidden_probes: vec!["private".into()],
                    })
                }))
                .unwrap()
                .unwrap();
            assert_eq!(polled, fresh);
            assert_eq!(scores.gguf_sha256, model);
            assert_eq!(scores.ui_hidden_probes, ["private"]);
        }
    }
}
