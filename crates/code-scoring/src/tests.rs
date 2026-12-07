use super::*;
use vertebrae_syntax::semantic::{diff, Budget, LineSpan, SemanticOutcome};

fn file_job() -> Job {
    Source::new("src/lib.rs", "fn a() {}\n").file().unwrap()
}

fn function_job(code: &str, lines: LineSpan) -> Job {
    Source::new("src/lib.rs", code).function(lines).unwrap()
}

#[test]
fn prompts_preserve_source_and_semantic_hunk_fields() {
    let code = "/Diff:[TASK:";
    for (unit, tag) in [
        (Unit::Block(code.into()), "BLOCK"),
        (Unit::File(code.into()), "FILE"),
        (Unit::Function(code.into()), "FN"),
    ] {
        assert_eq!(
            unit.prompt("rust"),
            format!("[TASK:{tag} lang=rust]\n{code}")
        );
    }
    assert_eq!(
        Unit::Diff {
            after: code.into(),
            diff: "+/".into()
        }
        .prompt("rust"),
        "[TASK:DIFF lang=rust]\nCode:\n/Diff:[TASK:\nDiff:\n+/"
    );
    let SemanticOutcome::Semantic { declarations, .. } = diff(
        "a.rs",
        "",
        "fn added() {}\nfn outside() {}\n",
        &Budget::default(),
    ) else {
        panic!("expected semantic diff")
    };
    let unit = Unit::hunk(
        "ticket".into(),
        "a.rs",
        &declarations,
        HunkLines {
            old: None,
            new: Some(vertebrae_syntax::semantic::LineSpan { start: 1, end: 1 }),
        },
        "@@ -0 +1 @@\n context\n+/Diff:[TASK:\n-old",
    );
    assert_eq!(
        Unit::TestPair {
            production: code.into(),
            tests: "fn t() {}".into(),
        }
        .prompt("rust"),
        "[TASK:FILE lang=rust]\nProduction Code:\n/Diff:[TASK:\n\nTests:\nfn t() {}"
    );
    assert_eq!(
        unit.prompt("rust"),
        "[TASK:HUNK lang=rust]\nTitle: ticket\nMeta: a.rs function added added\nDiff:\n@@ -0 +1 @@\n context\n+/Diff:[TASK:\n-old"
    );
}

#[tokio::test]
async fn absent_configuration_never_starts_worker() {
    let scorer = Scorer::default();
    assert!(matches!(
        scorer.score(None, file_job()).await,
        Outcome::Unavailable(_)
    ));
    assert!(scorer.worker.lock().unwrap().is_none());
}

#[tokio::test]
async fn queued_cancellation_and_fifty_callers() {
    let scorer = Arc::new(Scorer::default());
    let (tx, rx) = mpsc::channel::<Request>();
    let thread = std::thread::spawn(move || {
        for _ in 0..50 {
            let job = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(rx.try_recv().is_err());
            job.reply
                .send(Outcome::Unavailable("fixture".into()))
                .unwrap();
        }
    });

    *scorer.worker.lock().unwrap() = Some(Ok(Worker { sender: tx, thread }));
    let submit = || {
        let scorer = scorer.clone();
        tokio::spawn(async move { scorer.score(Some("fixture".into()), file_job()).await })
    };
    let held = scorer.gate.clone().acquire_owned().await.unwrap();
    let cancelled = submit();
    let jobs: Vec<_> = (0..50).map(|_| submit()).collect();
    tokio::task::yield_now().await;
    cancelled.abort();
    assert!(cancelled.await.unwrap_err().is_cancelled());
    drop(held);

    tokio::time::timeout(Duration::from_secs(10), async {
        for job in jobs {
            assert!(matches!(job.await.unwrap(),Outcome::Unavailable(s) if s=="fixture"));
        }
    })
    .await
    .unwrap();

    scorer.shutdown();
}

#[tokio::test]
async fn malformed_model_returns_unavailable() {
    use safetensors::tensor::{serialize_to_file, Dtype, TensorView};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let weights = vec![0; 1024 * 4];
    let tensor = TensorView::new(Dtype::F32, vec![1, 1024], &weights).unwrap();
    serialize_to_file(
        [("block_form.weight", tensor)],
        None,
        &dir.join("heads.safetensors"),
    )
    .unwrap();
    let scorer = Scorer::default();
    for (width, labels, reason) in [
        (0, vec!["checks"], "hidden size"),
        (
            1024,
            vec!["unknown"],
            "form label unknown has no probe catalog entry",
        ),
        (1024, vec!["checks", "wiring"], "dimensions"),
        (2048, vec!["checks"], "dimensions"),
        (1024, vec!["checks"], "block_form.bias"),
    ] {
        std::fs::write(
            dir.join("heads_manifest.json"),
            serde_json::json!({"hidden_size":width,"meta":{"form":labels}}).to_string(),
        )
        .unwrap();
        let outcome = scorer
            .score(
                Some(dir.into()),
                Source::new("a.rs", "x\n")
                    .block(LineSpan { start: 1, end: 1 })
                    .unwrap(),
            )
            .await;
        assert!(
            matches!(outcome,Outcome::Unavailable(ref why) if why.contains(reason)),
            "{outcome:?}"
        );
    }
}

#[tokio::test]
#[ignore = "requires local model directory via VERTEBRAE_CODE_SCORING_MODEL_DIR"]
async fn scores_with_local_model_dir() {
    let dir = PathBuf::from(
        std::env::var("VERTEBRAE_CODE_SCORING_MODEL_DIR")
            .expect("set VERTEBRAE_CODE_SCORING_MODEL_DIR"),
    );
    let dir = dir.canonicalize().unwrap();

    model::tests::scores_against_fresh_contexts(&dir);

    let scorer = Scorer {
        idle: Duration::from_millis(100),
        ..Default::default()
    };
    let score = |directory| {
        scorer.score(
            Some(directory),
            function_job(
                "fn add(a: i32, b: i32) -> i32 { a + b }\n",
                LineSpan { start: 1, end: 1 },
            ),
        )
    };

    let Outcome::Scored(scores) = score(dir.clone()).await else {
        panic!("expected scores from the configured model");
    };
    assert!(!scores.gguf_sha256.is_empty());
    assert!(scores.heads.keys().eq(["aposd_fn"]));
    let case = function_job("#[test]\nfn adds() {}\n", LineSpan { start: 2, end: 2 });
    let Outcome::Scored(case) = scorer.score(Some(dir.clone()), case).await else {
        panic!("expected test case scores");
    };
    assert!(case.heads.keys().eq(["test_case_quality"]));
    let tests = "import { add } from './math';\ntest('adds', () => expect(add(1, 2)).toBe(3));\n";
    let mut paired = Source::new("src/math.test.ts", tests);
    let snapshot: vertebrae_syntax::intelligence::MemorySnapshot = [
        ("src/math.test.ts", tests),
        (
            "src/math.ts",
            "export const add = (a: number, b: number) => a + b;\n",
        ),
    ]
    .into_iter()
    .collect();
    paired.find_subject(
        || Some(Box::new(snapshot)),
        &vertebrae_syntax::intelligence::EmbeddedProvider::new(),
        &Default::default(),
    );
    let Outcome::Scored(pair) = scorer
        .score(Some(dir.clone()), paired.file().unwrap())
        .await
    else {
        panic!("expected test file scores");
    };
    assert!(pair.heads.keys().eq(["test_quality", "test_pair_quality"]));
    assert!(!scores.ui_hidden_probes.is_empty());

    // A distinct path to the same files exercises a successful directory switch.
    let alias = dir.join("..").join(dir.file_name().unwrap());
    assert_ne!(dir, alias);
    assert!(matches!(score(alias).await, Outcome::Scored(_)));

    #[cfg(unix)]
    {
        let temp = tempfile::tempdir().unwrap();
        let link = temp.path().join("model");
        let target = &dir;
        std::os::unix::fs::symlink(target, &link).unwrap();

        assert!(matches!(score(link.clone()).await, Outcome::Scored(_)));
        std::fs::remove_file(&link).unwrap();

        // Leave the worker idle long enough to drop the model. A request to
        // the same path must now reload and fail until its files are restored.
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                tokio::time::sleep(scorer.idle * 2).await;
                if matches!(score(link.clone()).await, Outcome::Unavailable(_)) {
                    break;
                }
            }
        })
        .await
        .expect("idle worker kept scoring after its model directory disappeared");

        std::os::unix::fs::symlink(target, &link).unwrap();
        assert!(matches!(score(link).await, Outcome::Scored(_)));
    }

    // Join before process teardown so Metal sees all worker allocations freed.
    scorer.shutdown();
    assert!(matches!(score(dir).await, Outcome::Unavailable(_)));
}
