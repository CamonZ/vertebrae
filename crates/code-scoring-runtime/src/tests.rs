use super::*;
use vertebrae_code_scoring::Source;
use vertebrae_syntax::semantic::LineSpan;

fn file_job() -> Job {
    Source::new("src/lib.rs", "fn a() {}\n").file().unwrap()
}

fn function_job(code: &str, lines: LineSpan) -> Job {
    Source::new("src/lib.rs", code).function(lines).unwrap()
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

/// A model directory whose heads do not load answers unavailable with
/// the reason, and the worker keeps serving.
#[tokio::test]
async fn malformed_model_returns_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("heads_manifest.json"),
        serde_json::json!({"hidden_size":0,"meta":{}}).to_string(),
    )
    .unwrap();
    let scorer = Scorer::default();
    for _ in 0..2 {
        let outcome = scorer.score(Some(temp.path().into()), file_job()).await;
        assert!(
            matches!(outcome,Outcome::Unavailable(ref why) if why.contains("hidden size")),
            "{outcome:?}"
        );
    }
    scorer.shutdown();
}

#[tokio::test]
#[ignore = "requires local model directory via VERTEBRAE_CODE_SCORING_MODEL_DIR"]
async fn scores_with_local_model_dir() {
    let dir = PathBuf::from(
        std::env::var("VERTEBRAE_CODE_SCORING_MODEL_DIR")
            .expect("set VERTEBRAE_CODE_SCORING_MODEL_DIR"),
    );
    let dir = dir.canonicalize().unwrap();

    backbone::tests::scores_against_fresh_contexts(&dir);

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
