use super::*;
use vertebrae_syntax::semantic::{diff, Budget, SemanticOutcome};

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
    assert_eq!(unit.prompt("rust"), "[TASK:HUNK lang=rust]\nTitle: ticket\nMeta: a.rs function added added\nDiff:\n+/Diff:[TASK:\n-old");
}

#[tokio::test]
async fn absent_configuration_never_starts_worker() {
    let scorer = Scorer::default();
    assert!(matches!(
        scorer
            .score(None, "rust".into(), Unit::File(String::new()))
            .await,
        Outcome::Unavailable(_)
    ));
    assert!(scorer.worker.get().is_none());
}

#[tokio::test]
async fn queued_cancellation_and_fifty_callers() {
    let scorer = Arc::new(Scorer::default());
    let (tx, rx) = mpsc::channel::<Request>();
    scorer.worker.set(Ok(tx)).unwrap();
    let submit = || {
        let scorer = scorer.clone();
        tokio::spawn(async move {
            scorer
                .score(
                    Some("fixture".into()),
                    String::new(),
                    Unit::File(String::new()),
                )
                .await
        })
    };
    let held = scorer.gate.clone().acquire_owned().await.unwrap();
    let cancelled = submit();
    let jobs: Vec<_> = (0..50).map(|_| submit()).collect();
    tokio::task::yield_now().await;
    cancelled.abort();
    assert!(cancelled.await.unwrap_err().is_cancelled());
    drop(held);
    let worker = std::thread::spawn(move || {
        for _ in 0..50 {
            let job = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(rx.try_recv().is_err());
            job.reply
                .send(Outcome::Unavailable("fixture".into()))
                .unwrap();
        }
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        for job in jobs {
            assert!(matches!(job.await.unwrap(),Outcome::Unavailable(s) if s=="fixture"));
        }
    })
    .await
    .unwrap();
    worker.join().unwrap();
}

#[tokio::test]
async fn malformed_model_returns_unavailable() {
    use safetensors::tensor::{serialize_to_file, Dtype, TensorView};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    let weights = vec![0; 2048 * 4];
    let tensor = TensorView::new(Dtype::F32, vec![1, 2048], &weights).unwrap();
    serialize_to_file(
        [("block_form.weight", tensor)],
        None,
        &dir.join("heads.safetensors"),
    )
    .unwrap();
    let scorer = Scorer::default();
    for (width, labels, reason) in [
        (7, vec!["one"], "hidden size"),
        (2048, vec!["one", "two"], "dimensions"),
        (2048, vec!["one"], "block_form.bias"),
    ] {
        std::fs::write(
            dir.join("heads_manifest.json"),
            serde_json::json!({"hidden_size":width,"meta":{"form":labels}}).to_string(),
        )
        .unwrap();
        let outcome = scorer
            .score(Some(dir.into()), "rust".into(), Unit::Block(String::new()))
            .await;
        assert!(
            matches!(outcome,Outcome::Unavailable(ref why) if why.contains(reason)),
            "{outcome:?}"
        );
    }
}
