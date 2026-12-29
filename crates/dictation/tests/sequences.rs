//! Random command sequences against the production service, compared after every
//! step with a reference machine that is kept as naive as possible.
//!
//! Hegel shrinks a failure and saves it under `.hegel/`. Add its sequence to
//! `REGRESSIONS`, which replays every sequence worth keeping on each run.

mod support;

use hegel::TestCase;
use hegel::generators as gs;
use std::sync::Arc;
use support::{Stage, error, partial, staged, status, transcript};
use uuid::Uuid;
use vertebrae_dictation::{
    Access, Dictation, DictationEvent, DictationFailure, DictationStartError, DictationStatus,
    DictationUpdate,
};

use DictationFailure::{MicrophoneDenied, MicrophoneLost, MicrophoneUnavailable, RecognizerFailed};
use DictationStatus::{Cancelled, Recording, Starting, Transcribing};
use Op::*;

/// Sessions are numbered from the oldest and wrap around.
#[derive(Debug, Clone, Copy)]
enum Op {
    Start,
    StartAgain(usize),
    Stop(usize),
    Cancel(usize),
    CancelActive,
    Allow,
    AllowWithoutDevice,
    Deny,
    Speak(u8),
    Unplug,
    Partial(usize, u64),
    Finish(usize),
    Fail(usize),
}

const REGRESSIONS: &[&[Op]] = &[
    // Found while writing the service: its thread outlived the session when the
    // device or the engine kept a sink.
    &[Start, Allow, Stop(0), Finish(0)],
    &[Start, Allow, Cancel(0)],
    // Permission arrives for a cancelled session while the next one waits.
    &[
        Start,
        Cancel(0),
        Start,
        Allow,
        Speak(3),
        Stop(1),
        Finish(0),
        Finish(1),
    ],
    &[Start, Stop(0), Allow],
    // Repeated stops and transcripts, and previews out of order.
    &[
        Start,
        Allow,
        Partial(0, 2),
        Partial(0, 1),
        Stop(0),
        Stop(0),
        Partial(0, 2),
        Partial(0, 3),
        Finish(0),
        Finish(0),
        Partial(0, 9),
        Stop(0),
        Cancel(0),
    ],
    // Shrunk from a machine that showed previews before it was recording.
    &[Start, Partial(0, 1)],
    // A transcript without a stop does not end the recording.
    &[Start, Allow, Finish(0), Speak(1), Stop(0), Finish(0)],
    // Late callbacks of one session while another records.
    &[
        Start,
        Allow,
        Stop(0),
        Cancel(0),
        Start,
        Allow,
        Partial(0, 1),
        Finish(0),
        Fail(0),
        Stop(0),
        Speak(2),
        Stop(1),
        Finish(1),
    ],
    // Audio and a lost device after the microphone was released.
    &[Start, Allow, Stop(0), Speak(5), Unplug, Finish(0)],
    &[
        Start,
        Allow,
        Unplug,
        Start,
        Deny,
        Start,
        AllowWithoutDevice,
        Start,
        Allow,
        CancelActive,
    ],
];

struct Session {
    id: Uuid,
    /// The last status, or `None` once the session is over.
    status: Option<DictationStatus>,
    preview: u64,
    spoken: usize,
    prompted: bool,
}

/// What dictation is specified to do.
#[derive(Default)]
struct Reference {
    sessions: Vec<Session>,
    events: Vec<DictationEvent>,
}

impl Reference {
    fn active(&self) -> Option<usize> {
        self.sessions.iter().position(|s| s.status.is_some())
    }

    fn in_status(&self, session: usize, statuses: &[DictationStatus]) -> bool {
        self.sessions[session]
            .status
            .is_some_and(|status| statuses.contains(&status))
    }

    fn report(&mut self, session: usize, update: DictationUpdate) {
        self.sessions[session].status = match &update {
            DictationUpdate::Status { status } if *status != Cancelled => Some(*status),
            DictationUpdate::Partial { .. } => self.sessions[session].status,
            _ => None,
        };
        self.events.push(DictationEvent {
            session_id: self.sessions[session].id,
            update,
        });
    }

    fn end(&mut self, session: usize, update: DictationUpdate) {
        if self.sessions[session].status.is_some() {
            self.report(session, update);
        }
    }

    fn answer(&mut self, update: DictationUpdate) {
        if let Some(active) = self.active()
            && self.in_status(active, &[Starting])
        {
            self.report(active, update);
        }
        for session in &mut self.sessions {
            session.prompted = false;
        }
    }
}

struct Run {
    dictation: Dictation,
    stage: Arc<Stage>,
    reference: Reference,
}

impl Run {
    fn new() -> Self {
        let (dictation, stage) = staged(None);
        Self {
            dictation,
            stage,
            reference: Reference::default(),
        }
    }

    fn apply(&mut self, op: Op) {
        let count = self.reference.sessions.len();
        let pick = |session: usize| session % count.max(1);
        // Whether the caller, and not the session's thread, does the work. Then
        // the outcome must be visible as soon as the call returns.
        let mut immediate = true;
        match op {
            Start => self.start(),
            StartAgain(_) | Stop(_) | Cancel(_) | Partial(..) | Finish(_) | Fail(_)
                if count == 0 => {}
            StartAgain(session) => {
                let expected = match self.reference.active() {
                    Some(_) => DictationStartError::Busy,
                    None => DictationStartError::SessionReused,
                };
                let id = self.reference.sessions[pick(session)].id;
                assert_eq!(self.dictation.start(id), Err(expected));
            }
            Stop(session) => {
                let session = pick(session);
                self.dictation.stop(self.reference.sessions[session].id);
                if self.reference.in_status(session, &[Starting]) {
                    self.reference.report(session, status(Cancelled));
                } else if self.reference.in_status(session, &[Recording]) {
                    self.reference.report(session, status(Transcribing));
                    let spoken = self.reference.sessions[session].spoken;
                    self.stage
                        .wait_for("all audio", |seen| seen.utterances[session].finished);
                    let heard = self
                        .stage
                        .with(|seen| seen.utterances[session].samples.len());
                    assert_eq!(heard, spoken, "every word before the stop counts");
                }
            }
            Cancel(session) => {
                let session = pick(session);
                self.dictation.cancel(self.reference.sessions[session].id);
                self.reference.end(session, status(Cancelled));
            }
            CancelActive => {
                self.dictation.cancel_active();
                if let Some(active) = self.reference.active() {
                    self.reference.end(active, status(Cancelled));
                }
            }
            Allow | AllowWithoutDevice | Deny => {
                immediate = false;
                self.answer(op);
            }
            Speak(samples) => {
                if self.stage.with(|seen| seen.sinks.is_empty()) {
                    return;
                }
                self.stage.speak(&vec![0.5; samples.into()]);
                if let Some(active) = self.reference.active()
                    && self.reference.in_status(active, &[Recording])
                {
                    self.reference.sessions[active].spoken += usize::from(samples);
                }
            }
            Unplug => {
                if self.stage.with(|seen| seen.sinks.is_empty()) {
                    return;
                }
                immediate = false;
                self.stage.unplug();
                if let Some(active) = self.reference.active()
                    && self.reference.in_status(active, &[Recording])
                {
                    self.reference.end(active, error(MicrophoneLost));
                }
            }
            Partial(session, revision) => {
                let session = pick(session);
                let text = format!("{session}: preview {revision}");
                self.stage.results(session).partial(revision, text.clone());
                if self
                    .reference
                    .in_status(session, &[Recording, Transcribing])
                    && revision > self.reference.sessions[session].preview
                {
                    self.reference.sessions[session].preview = revision;
                    self.reference.report(session, partial(&text));
                }
            }
            Finish(session) => {
                let session = pick(session);
                let text = format!("{session}: transcript");
                self.stage.results(session).finish(text.clone());
                if self.reference.in_status(session, &[Transcribing]) {
                    self.reference.end(session, transcript(&text));
                }
            }
            Fail(session) => {
                let session = pick(session);
                self.stage.results(session).fail(RecognizerFailed);
                self.reference.end(session, error(RecognizerFailed));
            }
        }
        self.compare(immediate);
    }

    fn start(&mut self) {
        let id = Uuid::new_v4();
        if self.reference.active().is_some() {
            assert_eq!(self.dictation.start(id), Err(DictationStartError::Busy));
            return;
        }
        assert_eq!(self.dictation.start(id), Ok(()));
        self.reference.sessions.push(Session {
            id,
            status: None,
            preview: 0,
            spoken: 0,
            prompted: true,
        });
        let session = self.reference.sessions.len() - 1;
        self.reference.report(session, status(Starting));
        let prompts = self.reference.sessions.len();
        self.stage
            .wait_for("the access prompt", |seen| seen.prompts.len() == prompts);
    }

    /// The system answers every open prompt at once.
    fn answer(&mut self, op: Op) {
        let prompted: Vec<usize> = (0..self.reference.sessions.len())
            .filter(|session| self.reference.sessions[*session].prompted)
            .collect();
        self.stage
            .with(|seen| seen.open_fails = matches!(op, AllowWithoutDevice));
        let (access, update) = match op {
            Deny => (Access::Denied, error(MicrophoneDenied)),
            AllowWithoutDevice => (Access::Granted, error(MicrophoneUnavailable)),
            _ => (Access::Granted, status(Recording)),
        };
        self.stage.answer(access);
        self.reference.answer(update);
        // The threads of sessions that are over must end by themselves.
        let recording = self.reference.active();
        self.stage.wait_for("ended sessions", |seen| {
            prompted
                .iter()
                .all(|session| Some(*session) == recording || seen.utterances[*session].dropped)
        });
    }

    fn compare(&self, immediate: bool) {
        let expected = &self.reference.events;
        let recording = self
            .reference
            .active()
            .is_some_and(|active| self.reference.in_status(active, &[Recording]));
        if !immediate {
            self.stage.wait_for("the reference's outcome", |seen| {
                seen.events.len() >= expected.len() && seen.open_streams == usize::from(recording)
            });
        }
        assert_eq!(&self.stage.events(), expected);
        self.stage.with(|seen| {
            assert_eq!(
                seen.open_streams,
                usize::from(recording),
                "open microphones"
            );
            assert!(seen.most_open_streams <= 1, "two microphones were open");
        });
    }

    /// Nothing may still be running or reporting once the application is gone.
    fn close(mut self) {
        self.apply(Deny);
        if let Some(active) = self.reference.active() {
            self.reference.end(active, status(Cancelled));
        }
        drop(self.dictation);
        self.stage.wait_for("every session's thread", |seen| {
            seen.utterances.iter().all(|utterance| utterance.dropped)
        });
        assert_eq!(self.stage.events(), self.reference.events);
        assert_eq!(self.stage.with(|seen| seen.open_streams), 0);
    }
}

fn draw_op(tc: &TestCase) -> Op {
    let session = tc.draw(gs::integers::<usize>().max_value(3));
    match tc.draw(gs::integers::<u8>().max_value(19)) {
        0..=2 => Start,
        3..=5 => Allow,
        6..=7 => Stop(session),
        8..=9 => Finish(session),
        10..=11 => Partial(
            session,
            tc.draw(gs::integers::<u64>().min_value(1).max_value(4)),
        ),
        12..=13 => Speak(tc.draw(gs::integers::<u8>().max_value(9))),
        14 => Cancel(session),
        15 => Fail(session),
        16 => Unplug,
        17 => CancelActive,
        18 => StartAgain(session),
        _ if tc.draw(gs::booleans()) => Deny,
        _ => AllowWithoutDevice,
    }
}

#[hegel::test(test_cases = 2_000)]
fn sessions_agree_with_the_reference_under_any_command_sequence(tc: TestCase) {
    let steps = tc.draw(gs::integers::<usize>().max_value(40));
    let mut run = Run::new();
    for _ in 0..steps {
        let op = draw_op(&tc);
        tc.note(&format!("{op:?}"));
        run.apply(op);
    }
    run.close();
}

#[test]
fn kept_sequences_agree_with_the_reference() {
    for sequence in REGRESSIONS {
        let mut run = Run::new();
        for op in *sequence {
            run.apply(*op);
        }
        run.close();
    }
}
