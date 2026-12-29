//! Records runs of the production service for `everystate conform` against
//! `verification/dictation/Dictation.tla`. `verification/dictation/check.py`
//! runs this and checks the recordings.

mod support;

use std::fmt::Write as _;
use std::sync::Arc;

use serde_json::json;
use support::{Stage, staged, status, transcript};
use uuid::Uuid;
use vertebrae_dictation::{
    Access, Dictation, DictationFailure, DictationStatus, DictationUpdate, ResultSink,
};

/// The two sessions and drafts of the model. The drafts stand in for the chat
/// composer: they insert a transcript where its session was started.
struct Recorder {
    dictation: Dictation,
    stage: Arc<Stage>,
    sessions: [Uuid; 2],
    origins: [Option<usize>; 2],
    selected: usize,
    trace: String,
}

impl Recorder {
    fn new() -> Self {
        let (dictation, stage) = staged(None);
        let mut recorder = Self {
            dictation,
            stage,
            sessions: [Uuid::new_v4(), Uuid::new_v4()],
            origins: [None; 2],
            selected: 0,
            trace: String::new(),
        };
        recorder.observe();
        recorder
    }

    fn observe(&mut self) {
        let draft = |index: usize| format!("d{}", index + 1);
        let state = self.stage.with(|seen| {
            let updates = |session: usize| {
                seen.events
                    .iter()
                    .filter(|event| event.session_id == self.sessions[session])
                    .map(|event| &event.update)
                    .collect::<Vec<_>>()
            };
            let phase = |session| {
                updates(session)
                    .iter()
                    .rev()
                    .find_map(|update| match update {
                        DictationUpdate::Status { status } => Some(match status {
                            DictationStatus::Starting => "starting",
                            DictationStatus::Recording => "recording",
                            DictationStatus::Transcribing => "transcribing",
                            DictationStatus::Cancelled => "cancelled",
                        }),
                        DictationUpdate::Final { .. } => Some("done"),
                        DictationUpdate::Error { .. } => Some("failed"),
                        DictationUpdate::Partial { .. } => None,
                    })
                    .unwrap_or("new")
            };
            let shown = |session| {
                updates(session)
                    .iter()
                    .rev()
                    .find_map(|update| match update {
                        DictationUpdate::Partial { text } => text.parse::<u64>().ok(),
                        _ => None,
                    })
                    .unwrap_or(0)
            };
            let commits = |session: usize| {
                let count = |draft| {
                    let written = |update: &&DictationUpdate| {
                        matches!(update, DictationUpdate::Final { .. })
                            && self.origins[session] == Some(draft)
                    };
                    updates(session).into_iter().filter(written).count()
                };
                json!({"d1": count(0), "d2": count(1)})
            };
            // The device does not know the session, which is the active one.
            let recording = (0..2).find(|session| phase(*session) == "recording");
            let capturing: Vec<_> = (0..seen.open_streams)
                .map(|_| recording.map_or("nobody".into(), |s| format!("s{}", s + 1)))
                .collect();
            let origin = |session: usize| self.origins[session].map_or("none".into(), draft);
            json!({
                "phase": {"s1": phase(0), "s2": phase(1)},
                "shown": {"s1": shown(0), "s2": shown(1)},
                "origin": {"s1": origin(0), "s2": origin(1)},
                "commits": {"s1": commits(0), "s2": commits(1)},
                "selected": draft(self.selected),
                "capturing": capturing,
            })
        });
        writeln!(self.trace, "{}", json!({ "state": state })).unwrap();
    }

    fn select(&mut self, draft: usize) {
        self.selected = draft;
        self.observe();
    }

    fn start(&mut self, session: usize) {
        self.dictation.start(self.sessions[session]).unwrap();
        self.origins[session] = Some(self.selected);
        self.stage.wait_for("the access prompt", |seen| {
            seen.prompts.len() == session + 1
        });
        self.observe();
    }

    fn answer(&mut self, session: usize, access: Access) {
        self.stage.answer(access);
        let outcome = match access {
            Access::Granted => status(DictationStatus::Recording),
            Access::Denied => support::error(DictationFailure::MicrophoneDenied),
        };
        self.stage.wait_for_update(self.sessions[session], &outcome);
        self.observe();
    }

    fn stop(&mut self, session: usize) {
        self.dictation.stop(self.sessions[session]);
        self.observe();
    }

    fn cancel(&mut self, session: usize) {
        self.dictation.cancel(self.sessions[session]);
        self.observe();
    }

    fn unplug(&mut self, session: usize) {
        self.stage.unplug();
        let lost = support::error(DictationFailure::MicrophoneLost);
        self.stage.wait_for_update(self.sessions[session], &lost);
        self.stage
            .wait_for("the release", |seen| seen.open_streams == 0);
        self.observe();
    }

    fn engine(&mut self, session: usize, report: impl FnOnce(ResultSink)) {
        report(self.stage.results(session));
        self.observe();
    }

    fn save(self, name: &str) {
        let Some(directory) = std::env::var_os("VTB_DICTATION_TRACES") else {
            return;
        };
        std::fs::create_dir_all(&directory).unwrap();
        let path = std::path::Path::new(&directory).join(format!("{name}.jsonl"));
        std::fs::write(path, self.trace).unwrap();
    }
}

#[test]
fn reordered_and_repeated_results_across_a_draft_switch() {
    let mut run = Recorder::new();
    run.start(0);
    run.answer(0, Access::Granted);
    run.engine(0, |results| results.partial(2, "2"));
    run.engine(0, |results| results.partial(1, "1"));
    run.select(1);
    run.stop(0);
    run.stop(0);
    run.engine(0, |results| results.finish("said once"));
    run.engine(0, |results| results.finish("said once"));
    run.start(1);
    run.answer(1, Access::Granted);
    run.select(0);
    run.stop(1);
    run.engine(1, |results| results.finish("said after the switch"));
    let committed = run.stage.updates(run.sessions[0]);
    assert_eq!(committed.last(), Some(&transcript("said once")));
    run.save("reordered");
}

#[test]
fn late_results_of_a_cancelled_session_during_the_next() {
    let mut run = Recorder::new();
    run.start(0);
    run.answer(0, Access::Granted);
    run.stop(0);
    run.cancel(0);
    run.select(1);
    run.start(1);
    run.answer(1, Access::Granted);
    run.engine(0, |results| results.partial(1, "1"));
    run.engine(0, |results| results.finish("too late"));
    run.engine(1, |results| results.partial(1, "1"));
    run.cancel(1);
    run.engine(1, |results| results.partial(2, "2"));
    run.engine(1, |results| results.finish("too late"));
    run.save("late");
}

#[test]
fn restart_after_a_lost_device_and_denied_access() {
    let mut run = Recorder::new();
    run.start(0);
    run.answer(0, Access::Granted);
    run.unplug(0);
    run.start(1);
    run.answer(1, Access::Denied);
    run.engine(0, |results| results.finish("too late"));
    run.save("failures");
}

#[test]
fn a_late_grant_for_a_cancelled_session() {
    let mut run = Recorder::new();
    run.start(0);
    run.cancel(0);
    run.start(1);
    run.answer(1, Access::Granted);
    run.stop(1);
    run.engine(1, |results| {
        results.fail(DictationFailure::RecognizerFailed)
    });
    run.save("late-grant");
}
