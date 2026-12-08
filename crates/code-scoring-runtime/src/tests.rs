use super::*;
use vertebrae_code_scoring::Source;
use vertebrae_syntax::semantic::LineSpan;

fn file_job() -> Job {
    Source::new("src/lib.rs", "fn a() {}\n").file().unwrap()
}

fn function_job(code: &str, lines: LineSpan) -> Job {
    Source::new("src/lib.rs", code).function(lines).unwrap()
}

fn outcomes(jobs: Vec<Job>, directory: impl Fn() -> Option<PathBuf>) -> Vec<Outcome> {
    let mut outcomes = Vec::new();
    serve(jobs, directory, |outcome| outcomes.push(outcome));

    outcomes
}

/// Without an installed model every job is answered, unavailable.
#[test]
fn no_model_answers_every_job_unavailable() {
    let outcomes = outcomes(vec![file_job(), file_job()], || None);

    assert_eq!(outcomes.len(), 2);
    assert!(outcomes
        .iter()
        .all(|outcome| matches!(outcome, Outcome::Unavailable(_))));
}

/// A model directory whose heads do not load answers each job unavailable
/// with the reason, and serving goes on.
#[test]
fn malformed_model_returns_unavailable() {
    let temp = tempfile::tempdir().unwrap();
    std::fs::write(
        temp.path().join("heads_manifest.json"),
        serde_json::json!({"hidden_size":0,"meta":{}}).to_string(),
    )
    .unwrap();

    let outcomes = outcomes(vec![file_job(), file_job()], || Some(temp.path().into()));

    assert_eq!(outcomes.len(), 2);
    for outcome in outcomes {
        assert!(
            matches!(outcome, Outcome::Unavailable(ref why) if why.contains("hidden size")),
            "{outcome:?}"
        );
    }
}

#[test]
#[ignore = "requires local model directory via VERTEBRAE_CODE_SCORING_MODEL_DIR"]
fn scores_with_local_model_dir() {
    let dir = PathBuf::from(
        std::env::var("VERTEBRAE_CODE_SCORING_MODEL_DIR")
            .expect("set VERTEBRAE_CODE_SCORING_MODEL_DIR"),
    );
    let dir = dir.canonicalize().unwrap();

    backbone::tests::scores_against_fresh_contexts(&dir);

    let function = function_job(
        "fn add(a: i32, b: i32) -> i32 { a + b }\n",
        LineSpan { start: 1, end: 1 },
    );
    let case = function_job("#[test]\nfn adds() {}\n", LineSpan { start: 2, end: 2 });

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

    // A distinct path to the same files makes the third job reload.
    let alias = dir.join("..").join(dir.file_name().unwrap());
    assert_ne!(dir, alias);
    let seen = std::cell::Cell::new(0);

    let outcomes = outcomes(
        vec![function.clone(), case, paired.file().unwrap(), function],
        || {
            seen.set(seen.get() + 1);
            Some(if seen.get() <= 3 {
                dir.clone()
            } else {
                alias.clone()
            })
        },
    );

    let heads: Vec<Vec<String>> = outcomes
        .iter()
        .map(|outcome| match outcome {
            Outcome::Scored(scores) => {
                assert!(!scores.gguf_sha256.is_empty());
                assert!(!scores.ui_hidden_probes.is_empty());
                scores.heads.keys().cloned().collect()
            }
            Outcome::Unavailable(why) => panic!("unavailable: {why}"),
        })
        .collect();

    assert_eq!(
        heads,
        [
            vec!["aposd_fn"],
            vec!["test_case_quality"],
            vec!["test_quality", "test_pair_quality"],
            vec!["aposd_fn"],
        ]
    );
}
