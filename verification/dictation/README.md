# Dictation sessions

Two dictation sessions and two chat drafts, with previews and transcripts that
arrive late, repeated or out of order. Run from the repository root with Forge,
Python 3 and npm:

```sh
python3 verification/dictation/check.py            # model, controls, rejected traces
python3 verification/dictation/check.py --conform  # record production runs and check them
```

`scripts/validate.sh tla` and `tla-conform` run these in CI.

## Actions

| Action | Production, in `crates/dictation/src/service.rs` |
| --- | --- |
| Start | `Dictation::start` |
| Open | `Shared::open_microphone`, after access was granted |
| Fail | `Shared::fail`: access denied, no device or engine, a lost device, too much queued audio or an engine error |
| Stop, Cancel | `Dictation::stop`, `cancel` and `cancel_active` |
| Release | `Shared::release`. The caller of stop or cancel waits for it. A new session also closes a microphone that an ended one left open |
| Report | `ResultSink::partial` and `finish`, from any thread and at any time |
| Select, Send, the commit in Report | The chat composer. It is not part of this crate |

The model writes a transcript to the draft its session was started from. The
composer has to keep that promise and may never send a draft by itself. The
session events make it possible: each names its session, and the last one is the
session's only transcript, error or cancellation.

## Properties

- `ExclusiveCapture`: at most one microphone is open.
- `CommittedOnceToOrigin`: a transcript is written once, to the draft where its session began, and only when the session finished.
- `NoStaleWrites`: an ended session changes nothing, and previews only move forward.
- `OnlyTheUserSends`: a draft is sent only when the user asks.
- `MicrophoneReleased`: a stopped or ended session closes its microphone.
- `StoppedSessionEnds`, `StartResolves`: a stopped session ends, and a starting one starts recording or ends.

The last three assume that the user answers the access prompt, that the device
then opens or fails, that an open microphone can be closed, and that an engine
told to finish reports a transcript. They do not assume that the user ever stops
a recording. The control without fairness shows that the assumptions matter.
When an engine never reports, the user can still cancel.

## Bounds

Two sessions, two drafts, two previews and two transcripts per session, and one
send per draft. Each negative control turns off one guard through `Broken` and
must violate a named property.

## Conformance

`crates/dictation/tests/conformance.rs` runs the production service with a fake
microphone and recognizer, and records what its events and the microphone show
after each step. The test plays the composer. `sequences.rs` next to it compares
random command sequences with a reference machine written in Rust.

`violations/` holds traces that must be rejected. They are recordings whose last
line was changed by hand:

| Trace | Fault |
| --- | --- |
| late-result-commits | The transcript of a cancelled session is inserted while the next one records |
| wrong-draft | The transcript goes to the draft on screen |
| repeated-commit | A repeated transcript is inserted twice |
| older-preview | A delayed preview replaces a newer one |
| two-microphones | A second session records during the first |
