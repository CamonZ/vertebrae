use super::*;
use crate::{HunkLines, Scores, Source};
use hegel::{generators as gs, TestCase};
use vertebrae_syntax::{
    intelligence::{EmbeddedProvider, MemorySnapshot},
    semantic::LineSpan,
};

fn fixture(name: &str) -> String {
    let path = format!("{}/fixtures/wire/{name}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&path)
        .unwrap()
        .trim_end()
        .to_owned()
}

/// The frame's JSON body, without its length prefix.
fn body(frame: &[u8]) -> &str {
    let length = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
    assert_eq!(length, frame.len() - 4, "length prefix");

    std::str::from_utf8(&frame[4..]).unwrap()
}

fn function_job() -> Job {
    Source::new("src/lib.rs", "fn a() {}\n")
        .function(LineSpan { start: 1, end: 1 })
        .unwrap()
}

/// Fixtures written by hand pin the representation: each typed frame
/// encodes to exactly its fixture, and the fixture decodes back to it.
#[test]
fn frames_match_their_golden_fixtures() {
    let submit = Request::Submit {
        job: "7".into(),
        priority: Priority::Interactive,
        model: "m".into(),
        units: Units::one(function_job()),
    };
    let cancel = Request::Cancel { job: "7".into() };

    for (name, request) in [("submit.json", submit), ("cancel.json", cancel)] {
        let golden = fixture(name);

        assert_eq!(body(&encode_request(&request).unwrap()), golden, "{name}");
        assert_eq!(
            decode_request(golden.as_bytes()).unwrap(),
            request,
            "{name}"
        );
    }

    let scores = Scores {
        gguf_sha256: "abc".into(),
        heads: [(
            "aposd_fn".into(),
            [("deep_module".into(), 0.25)].into_iter().collect(),
        )]
        .into_iter()
        .collect(),
        ui_hidden_probes: vec![],
    };
    let responses = [
        (
            "result-scored.json",
            Response::Result {
                job: "7".into(),
                unit: 0,
                outcome: Outcome::Scored(scores),
            },
        ),
        (
            "result-unavailable.json",
            Response::Result {
                job: "7".into(),
                unit: 1,
                outcome: Outcome::Unavailable("no model installed".into()),
            },
        ),
        ("cancelled.json", Response::Cancelled { job: "7".into() }),
        (
            "error-queue-full.json",
            Response::Error(Rejection::QueueFull {
                job: "7".into(),
                capacity: 4096,
            }),
        ),
        (
            "error-unsupported-version.json",
            Response::Error(Rejection::UnsupportedVersion {
                found: 2,
                supported: 1,
            }),
        ),
        (
            "error-too-many-units.json",
            Response::Error(Rejection::TooManyUnits {
                job: "7".into(),
                units: 257,
                limit: 256,
            }),
        ),
        (
            "error-model-mismatch.json",
            Response::Error(Rejection::ModelMismatch {
                job: "7".into(),
                expected: "m".into(),
                actual: "n".into(),
            }),
        ),
    ];

    for (name, response) in responses {
        let golden = fixture(name);

        assert_eq!(body(&encode_response(&response).unwrap()), golden, "{name}");
        assert_eq!(
            decode_response(golden.as_bytes()).unwrap(),
            response,
            "{name}"
        );
    }
}

fn rejection(json: &str) -> Rejection {
    decode_request(json.as_bytes()).expect_err(json)
}

/// Each way a request can be wrong is refused with its own kind, before
/// anything acts on it.
#[test]
fn invalid_requests_are_refused_by_kind() {
    let submit = fixture("submit.json");
    let other_version = submit.replacen("\"version\":1", "\"version\":2", 1);

    assert_eq!(
        rejection(&other_version),
        Rejection::UnsupportedVersion {
            found: 2,
            supported: VERSION
        }
    );

    let unit = r#"{"passes":[{"prompt":"p","heads":["hunk_doing"]}]}"#;
    let units = vec![unit; MAX_UNITS + 1].join(",");
    let over = format!(
        r#"{{"version":1,"body":{{"type":"submit","job":"9","priority":"background","model":"m","units":[{units}]}}}}"#
    );

    assert_eq!(
        rejection(&over),
        Rejection::TooManyUnits {
            job: "9".into(),
            units: MAX_UNITS + 1,
            limit: MAX_UNITS
        }
    );

    let at_limit = over.replacen(&format!("{unit},"), "", 1);
    assert!(decode_request(at_limit.as_bytes()).is_ok());

    for malformed in [
        "not json".to_owned(),
        r#"{"body":{"type":"cancel","job":"7"}}"#.to_owned(),
        r#"{"version":1,"body":{"type":"stop","job":"7"}}"#.to_owned(),
        r#"{"version":1,"body":{"type":"cancel","job":"7","force":true}}"#.to_owned(),
        r#"{"version":1,"body":{"type":"cancel","job":"7"},"extra":0}"#.to_owned(),
        submit.replace("\"interactive\"", "\"urgent\""),
        submit.replace("aposd_fn", "no_such_head"),
        submit.replace(r#""heads":["aposd_fn"]"#, r#""heads":["aposd_fn","aposd_fn"]"#),
        submit.replace(r#""heads":["aposd_fn"]"#, r#""heads":[]"#),
        submit.replace(r#","gate":"[TASK:BLOCK lang=rust]\nfn a() {}\n""#, ""),
        submit.replace(r#""units":[{"#, r#""units":[{"key":"k","#),
        r#"{"version":1,"body":{"type":"submit","job":"7","priority":"interactive","model":"m","units":[]}}"#.to_owned(),
    ] {
        assert!(
            matches!(rejection(&malformed), Rejection::Malformed { .. }),
            "{malformed}"
        );
    }
}

/// A missing gate is no gate, as `null` is, for jobs no design head reads.
#[test]
fn a_missing_gate_is_no_gate() {
    let frame = |gate: &str| {
        format!(
            r#"{{"version":1,"body":{{"type":"submit","job":"1","priority":"background","model":"m","units":[{{"passes":[{{"prompt":"p","heads":["hunk_doing"]}}]{gate}}}]}}}}"#
        )
    };

    let missing = decode_request(frame("").as_bytes()).unwrap();
    let null = decode_request(frame(r#","gate":null"#).as_bytes()).unwrap();
    assert_eq!(missing, null);

    assert!(matches!(
        rejection(&frame(r#","gate":"g""#)),
        Rejection::Malformed { job: None, .. }
    ));
}

/// Neither side writes a frame the other would refuse to read.
#[test]
fn bodies_over_the_frame_limit_are_not_encoded() {
    let outcome = |reason: String| Response::Result {
        job: "7".into(),
        unit: 0,
        outcome: Outcome::Unavailable(reason),
    };

    let overhead = encode_response(&outcome(String::new())).unwrap().len() - 4;
    let limit = MAX_FRAME_BYTES as usize;

    let fits = encode_response(&outcome("x".repeat(limit - overhead))).unwrap();
    assert_eq!(fits.len() - 4, limit);

    assert_eq!(
        encode_response(&outcome("x".repeat(limit - overhead + 1))),
        Err(FrameTooLarge { bytes: limit + 1 })
    );
}

#[tokio::test]
async fn frames_over_the_limit_or_cut_short_are_not_read() {
    let mut over = &(MAX_FRAME_BYTES + 1).to_be_bytes()[..];
    assert!(matches!(
        read_frame(&mut over).await,
        Err(ReadError::TooLarge(length)) if length == MAX_FRAME_BYTES + 1
    ));

    let frame = encode_request(&Request::Cancel { job: "7".into() }).unwrap();
    for cut in [0, 2, 4, frame.len() - 1] {
        assert!(
            read_frame(&mut &frame[..cut]).await.unwrap().is_none(),
            "{cut}"
        );
    }

    let mut whole = &frame[..];
    assert_eq!(read_frame(&mut whole).await.unwrap().unwrap(), &frame[4..]);
}

const RUST: &str = "use std::sync::Mutex;\n\nfn run(lock: &Mutex<u32>) -> u32 {\n    *lock.lock().unwrap()\n}\n\npub struct Worker;\n\nimpl Worker {\n    pub async fn start(&self) {\n        tokio::spawn(async {});\n    }\n}\n\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn runs() {\n        assert_eq!(1, 1);\n    }\n}\n";
const TEST: &str =
    "import { add } from './math';\n\ntest('adds', () => {\n  expect(add(1, 2)).toBe(3);\n});\n";
const PYTHON: &str = "import asyncio\n\n\nasync def main():\n    await asyncio.sleep(1)\n\n\nclass Store:\n    def get(self, key):\n        return key\n";
const SHELL: &str = "#!/bin/sh\nset -eu\necho \"$1\"\n";

/// Sources of each kind the router tells apart, with a test file paired
/// with the code it tests.
fn sources() -> Vec<Source> {
    let mut test = Source::new("src/math.test.ts", TEST);
    let snapshot: MemorySnapshot = [
        ("src/math.test.ts", TEST),
        (
            "src/math.ts",
            "export const add = (a: number, b: number) => a + b;\n",
        ),
    ]
    .into_iter()
    .collect();
    test.find_subject(
        || Some(Box::new(snapshot)),
        &EmbeddedProvider::new(),
        &Default::default(),
    );

    vec![
        Source::new("src/worker.rs", RUST),
        test,
        Source::new("app/store.py", PYTHON),
        Source::new("scripts/run.sh", SHELL),
        Source::new("README.md", "# Title\n\nText.\n"),
    ]
}

/// Oracle: whatever the router makes of a source, the job the scorer
/// decodes is the job the caller routed (same passes, heads and gate), so
/// its key and every prompt the model reads are unchanged.
#[hegel::test(test_cases = 150)]
fn routed_jobs_cross_the_wire_unchanged(tc: TestCase) {
    let sources = sources();
    let source = &sources[tc.draw(gs::integers::<usize>().max_value(sources.len() - 1))];

    let lines = 22;
    let start = tc.draw(gs::integers::<u32>().min_value(1).max_value(lines));
    let end = tc.draw(gs::integers::<u32>().min_value(start).max_value(lines));
    let span = LineSpan { start, end };

    let job = match tc.draw(gs::integers::<u8>().max_value(4)) {
        0 => source.file(),
        1 => source.diff(format!("@@ -{start} +{end} @@\n+changed\n")),
        2 => source.block(span),
        3 => source.function(span),
        _ => Some(source.hunk(
            "Ticket title".into(),
            &[],
            HunkLines {
                old: None,
                new: Some(span),
            },
            "+changed\n",
        )),
    };
    let Some(job) = job else {
        return;
    };

    let priority = tc.draw(gs::sampled_from(vec![
        Priority::Interactive,
        Priority::Background,
    ]));

    let request = Request::Submit {
        job: "1".into(),
        priority,
        model: ModelVersion::pinned(),
        units: Units::new(vec![job.clone(), job.clone()]).unwrap(),
    };
    let frame = encode_request(&request).unwrap();
    let Request::Submit { units, .. } = decode_request(body(&frame).as_bytes()).unwrap() else {
        panic!("a submit decodes as a submit");
    };

    let prompts = |job: &Job| -> Vec<String> {
        job.gate()
            .into_iter()
            .chain(job.passes().iter().map(|pass| pass.prompt.as_str()))
            .map(str::to_owned)
            .collect()
    };

    for decoded in units.into_vec() {
        assert_eq!(decoded.key(), job.key());
        assert_eq!(prompts(&decoded), prompts(&job));
        assert_eq!(decoded, job);
    }
}
