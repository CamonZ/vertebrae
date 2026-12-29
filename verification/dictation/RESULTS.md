# Dictation acceptance results

Recorded on 2026-12-29 on an Apple silicon Mac with macOS 27.4, by an agent. The
[testing guide](../../docs/testing.md#dictation-into-each-kind-of-chat) has the
commands. Each group stands for itself.

## Models: passed

| Model | Bounds | States | Guards removed one at a time |
|---|---|---|---|
| [Dictation](README.md) | 2 sessions, 2 drafts, 2 previews and 2 transcripts per session, 1 send per draft | 828,328 | `late` (stale session) violates `NoStaleWrites`; 5 others and the run without fairness also fail as named |
| [ParakeetInstall](../parakeet-install/README.md) | 2 revisions, 2 attempts at a time, 4 that reach the network | 9,190 | `consent` violates `FetchNeedsConsent`; 5 others and the run without fairness also fail as named |

The assumptions are in the two READMEs. Recorded runs conform: 4 of the service,
3 of the composer and 4 of the installer. All 6 and 6 traces in `violations/` are
rejected, among them one of each recorded from production code without that guard.

## Deterministic checks: passed

Each of Claude, Codex and ACP: a new and a live chat, editing, one message per
Enter, denied access, silence, cancellation, a chat switch, a retry and a failed
send. The provider is a log of desktop commands. The installer's requests are
read from a local server, through declining, accepting, an interruption, a
restart and a changed license.

## Real model: passed

`scripts/verify-dictation.py`, 9 checks, with the four files matching their pinned
checksums and the network blocked for the dictation process. English and Spanish
recordings give the exact words in the draft of each kind of chat.

## Native app without a microphone: passed, with limits

A debug build with `dictation-replay`, driven in a macOS window. The providers were
the mock agents of `crates/daemon-acceptance`, which log what they receive.

- "Not now" left no file. Accepting and downloading fetched the model from
  Hugging Face. The app was killed twice during this: the decision was kept, and
  received files stayed inactive until they were verified after a restart.
- In a new and then the live chat of each provider, dictation showed a preview and
  filled the draft, and the provider's log did not change. After an edit, Return
  sent one message.
- No file of the app or its daemon had the audio as 16-bit or 32-bit samples or as
  base64. The daemon's log does contain messages after they are sent, as it did
  before dictation existed.

Codex and ACP were made the default for new chats by a temporary source change,
since the driver would not open the provider menu in the background. The mock Codex
does not answer plain text. Real provider accounts were not used.

## Physical microphone: pending

Nobody has exercised these yet: the macOS access prompts in a signed build, capture
from the selected device, natural speech mixing languages, and responsiveness
while speaking.
