# GUI Development

The GUI is a Tauri 2 + React 19 desktop application located in `crates/gui/`.

## Quick Start

```bash
cd crates/gui

# Install dependencies (first time only)
bun install --frozen-lockfile

# Start development mode (hot reload enabled)
bun run tauri:dev
```

## Local toolchain

Install Rust through rustup, Node.js for the GUI's Node-based tooling, and
[Bun 1.4.2](https://github.com/oven-sh/bun/releases/tag/bun-v1.4.2). Run
`scripts/setup.sh` at the repository root (or `scripts/install-forge.sh`
directly). It installs Forge v0.2.3 using the pinned installer revision
`1a743bd24ca2e8a974fd0e7007f985ef19d27873`, skips re-downloading when
`forge --forge-version` already matches, and runs `forge doctor` to verify that
Forge can load the workspace's Rust 1.99.1 backend. Add
`${FORGE_HOME:-$HOME/.forge}/bin` to your shell's `PATH`.

The Forge release supports Apple Silicon macOS and glibc Linux on x86-64 and
ARM64. Use `forge` for every Rust command: `forge build`, `forge run`,
`forge test`, `forge fmt`, `forge clippy` and `forge llvm-cov`. Only on other
hosts, or to troubleshoot a local build, export `VTB_RUST_DRIVER=cargo` before
setup and the local scripts, and run the same subcommands with `cargo`.

**Cache compatibility and rollback:** Locally, Forge keys compiled units and
native C/C++ objects in `${FORGE_HOME:-$HOME/.forge}/{store,native-cache}` by
toolchain and backend identity, so upgrading or downgrading Forge in place
preserves the store without corrupting existing entries; inspect reuse with
`forge store status` and prune stale entries with
`forge store gc --older-than 7d`. In CI (`.github/workflows/ci.yml`,
`release-build.yml`, and `acceptance-build.yml`), cache keys and restore-keys
hash `scripts/install-forge.sh`, so changing the pin starts a clean cache
namespace for the new version on `master` and avoids cross-version cache
clobbering. To roll back to the previous pin (`v0.1.8` /
`971009de17c8291a6086274a6cd971573eedddd0`), revert `scripts/install-forge.sh`
and `docker/gui-test-runner.Dockerfile` (which restores the prior CI cache key
namespace) and re-run `scripts/install-forge.sh` locally.

Use `bun install --frozen-lockfile` for local installs and `bun run <script>`
for GUI commands. Keep Node available for scripts that invoke it explicitly.
For dependency changes, update `package.json` and `bun.lock` with Bun. Refresh
`package-lock.json` with `npm install --package-lock-only` for direct local
Docker acceptance runs. GitHub CI, the acceptance build producer, and current
release refs install GUI dependencies from `bun.lock`.

## Run the native macOS GUI from a worktree

From the checkout, run `DOCKER_CONTEXT=colima scripts/gui-macos.sh start`.
The launcher seeds a private Sacrum and Postgres stack and builds the native
Tauri app in the foreground. The app opens in a macOS window. Use a separate
terminal to run `scripts/gui-macos.sh status` or `scripts/gui-macos.sh logs`,
with the same Docker context. `scripts/gui-macos.sh shell` opens a host shell
in the checkout with the same app home and backend connection.

Quit the app or interrupt the foreground command, then run
`scripts/gui-macos.sh stop` with the same context to remove the backend
containers and keep the database. The launcher stores the app home under
`test-output/macos-gui-home` in that checkout, and Codex's home under
`/tmp/vtb-codex-<key>`, so Claude and Codex sign-ins and history stay apart
from yours. Run provider sign-in commands through the launcher's shell to use
that environment. To reuse your own Claude and Codex logins instead, start with
`scripts/gui-macos.sh start --use-host-logins`. This links your login
Keychain, `~/.claude` and `~/.claude.json` into the app home
and uses `~/.codex`, so the app's Claude and Codex chats also land in your own
history. The next start without the flag removes those links. The launcher leaves `CARGO_INCREMENTAL` and `CARGO_PROFILE_DEV_DEBUG` unset by
default so Forge keeps local incremental compilation fast while reusing
`[profile.dev]` store entries across worktrees; explicit caller overrides pass
through to both Tauri and sidecar builds. The host development port defaults to
1420. Set `GUI_DEV_PORT` to use another port. The worktree daemon only accepts
the port it was started with and keeps running after the app quits, so run
`scripts/gui-macos.sh stop` before starting the same checkout on another port.

To run the app against a backend with two Linux machines, use the
[integration lab](testing.md#integration-lab). It sets `VTB_GUI_BACKEND_URL` and
`VTB_GUI_APP_HOME`, with which the launcher starts no backend of its own.

### Verify daemon isolation on macOS

Any debug or release build running from a checkout on macOS keeps its daemon,
data, IPC, enrollment and staged tools under that checkout's
`test-output/macos-gui-home`, even when started directly with
`bun run tauri:dev`. It never falls back to the installed app's
`~/Library/Application Support/Vertebrae`. A direct start still shares your
`config.toml`, managed local backend and Claude login. Use the launcher for
a private backend.

Both macOS development entry points run Tauri through a temporary per-launch
launchd job. This separates the GUI and its children from the initiating
agent's macOS privacy attribution. The helper forwards output and exit status
and removes only its own job. No Full Disk Access grant is copied or changed.
macOS may request separate access to the checkout volume for Python.
Each checkout has its own Tauri identifier, staged `vtb-daemon-dev` and
short Codex home. Only `--use-host-logins` opts into sharing the host Codex
server. A running worktree daemon keeps its original environment. When changing
login modes or upgrading an existing checkout, finish its runs and stop that
checkout's daemon with the launcher before relaunching.

The checkout is found from the executable's location. If you build into a
`CARGO_TARGET_DIR` outside the checkout, set `VTB_WORKTREE_DAEMON_DIR` or use
the launcher. An explicit `VTB_WORKTREE_DAEMON_DIR` always wins for the
daemon's data and IPC. Socket paths too long for macOS move to a short `/tmp`
directory named after a hash of the data directory.

The launcher uses machine setup to enroll and start a private daemon after
the sidecars build. Its process, log and binary live under
`test-output/macos-gui-home/daemon`. The launcher shell uses the checkout's
debug tools and backend. Use `scripts/gui-macos.sh status` for the local PID
and inspect `daemon.log` in that directory for startup failures. The PID is
informational. A file lock tracks process lifetime, and only the supervising
process signals its own child.

Registering this computer again, for example after signing in to another
account, restarts the checkout's running daemon so that it connects as the new
account. The old daemon exits before the new one starts, which interrupts its
steps and chats like any other stop. If it takes longer than a minute, setup
reports that the daemon did not restart. Start the daemon again once it is gone.
Opening the GUI or starting the service never restarts a running daemon.

1. With the installed app running, record its PID from
   `launchctl list com.vertebrae.daemon`. Use `DOCKER_CONTEXT=colima` for
   each launcher command.
2. Run `scripts/gui-macos.sh start` in A and
   `GUI_DEV_PORT=1421 scripts/gui-macos.sh start` in B. Confirm separate
   PIDs with each checkout's status command. Compare each GUI's backend and
   daemon ID with `vtb-daemon enrollment-status` in its launcher shell.
3. During an authorized long-running execution in A, quit and reopen A.
   Rebuild B. Check all three PIDs remain unchanged and A completes once.
4. Quit B and run `scripts/gui-macos.sh stop` there. Verify B stops before
   its backend and A and the installed daemon are unchanged. To adopt a new
   daemon build, wait for that checkout to go idle, then stop and start it.
   Quit and stop A when finished.

Run `python3 scripts/test_worktree_daemon.py` for isolated process checks, and
`forge test -p vertebrae-daemon --test worktree_isolation` to run daemons from
two checkouts beside a regular install in a test home. Run
`forge test -p vertebrae-daemon --test worktree_account_switch` to switch a
checkout between accounts while it is idle and busy.

For Linux GUI acceptance, see
[GUI-managed Docker smoke tests](testing.md#gui-managed-docker-smoke-tests).

The native File menu binds ⌘N to New Conversation and ⌘W to Close Tab.
⌘H hides the app, the red window button hides the main window, and ⌘Q quits.
These native shortcuts and window behaviors are macOS-only. The tab strip and
command palette are available on Linux.

### Verify a GUI change on macOS

Use the standalone Cua Driver CLI (`cua-driver`) to drive the native Tauri
window from a shell. This works across agents without an MCP registration.
Check `command -v cua-driver`, `cua-driver permissions status` and
`cua-driver status`. The driver needs Accessibility for input and Screen
Recording for captures. If the daemon is stopped, run `cua-driver serve` in
a separate terminal. Leave an existing daemon running for other sessions.

#### Select the worktree window

1. Start the launcher from the assigned worktree. In a separate terminal,
   run `DOCKER_CONTEXT=colima scripts/gui-macos.sh status`. Wait for healthy
   services and the launcher's foreground log to show the GUI running.
2. Run the wrapper from that checkout. It matches the `gui` process by its
   working directory (`crates/gui/src-tauri`) and uses a separate Cua Driver
   session per checkout. The launcher status PID belongs to the daemon.

   ```bash
   scripts/gui_cua.py windows
   scripts/gui_cua.py state
   scripts/gui_cua.py screenshot test-output/before.png
   ```

3. Confirm the visible project before sending input. If several windows are
   listed, pass the desired ID before each command, for example
   `scripts/gui_cua.py --window 123 state`. The wrapper checks the ID against
   the current process each time. If no unique process matches, inspect
   `lsof -nP -a -c '/^gui$/' -d cwd` and the launcher log.

Use `click` with an exact accessibility label or automation ID. The wrapper
looks up a fresh element token and refuses ambiguous matches. For example,
in an isolated project, check that a draft survives focus changes.

```bash
scripts/gui_cua.py key cmd n
scripts/gui_cua.py state
# After confirming the composer has focus
scripts/gui_cua.py type "Draft for focus check"
scripts/gui_cua.py key tab
scripts/gui_cua.py screenshot test-output/after.png
scripts/gui_cua.py end
```

Inspect the result before repeating any input. Run `scripts/gui_cua.py end`
when finished, even if the GUI has exited. Leave other sessions' windows
alone. If the driver is unavailable or the target is ambiguous, verify
manually or report the interaction as pending.

#### Exercise the change

1. On first launch, complete **Set up this machine** if it appears. At
   **Add your first project**, choose the worktree or a disposable fixture
   folder. Confirm the project in the sidebar and create any needed test
   data in the isolated backend.
2. Inspect the initial window, reproduce the ticket's steps, and check the
   visible result after each action. For example, to test tab handling,
   press ⌘N, confirm a new conversation opens, then press ⌘W and check
   which tab regains focus.
3. After a frontend reload, inspect the updated view before acting again.
   A Rust rebuild can replace the GUI process. Repeat window selection if
   the PID or window changes, then retry the original failure path.
4. Record the checkout, macOS version, fixture state, steps, expected and
   observed results, and any skipped checks. Keep useful screenshots or logs
   under `test-output/`. For provider-dependent checks, sign in through the
   launcher's shell and verify a completed turn before reporting success.

Run `scripts/validate.sh gui` for the GUI checks and use the existing Linux
acceptance lane for changes that affect its scenarios.
[See GUI testing and acceptance](testing.md#native-macos-gui-verification).

## Available Scripts

```bash
# Development
bun run dev              # Start Vite dev server only (port 1420)
bun run tauri:dev        # Start Tauri + Vite with hot reload

# Building
bun run build            # Build frontend (TypeScript + Vite)
bun run tauri:build      # Build production Tauri app
bun run package          # Build sidecars, stage them, then build the GUI bundle
bun run package:debug    # Same flow with debug sidecars and a debug GUI bundle

# Testing
bun run test             # Run tests once
bun run test:watch       # Run tests in watch mode
bun run test:coverage    # Run tests with coverage report
bun run bench:project-switch # Time project switches to their first chat row

# Code Quality
bun run lint             # Run ESLint with the strict lint ratchet
bun run typecheck:strict # Strict tsc ratchet (tsconfig.strict.json)
bun run ratchet:update   # Lower ratchet baselines after fixing legacy violations
bun run format           # Format with Prettier

# Utilities
bun run tauri            # Run any Tauri CLI command
bun run generate:types   # Generate TypeScript types from Rust
```

## Development Workflow

1. Run `bun run tauri:dev` to start the development environment
2. Edit React components in `src/` — changes hot reload automatically
3. Edit Rust backend in `src-tauri/src/` — Tauri rebuilds automatically
4. Run `bun run generate:types` after changing Rust command signatures

### Chat session transitions

The Phase 3b-1 reducer updates the same `ChatSession` record that the GUI reads.
The lifecycle describes execution. A pending question lives in the transcript,
a replay owns its cursor and generation, and a live reply can continue during
either operation. Resolving a question must preserve the draft and replay.

Keep the flat snapshot contract until the Phase 3d caller migration. At the
Phase 3b-1 review, 106 source and test files used `useChatStore`, including 47
that called `setState` directly. Catalog hydration and replay also restore
snapshots. Introducing a separate phase tag before migrating these writers
would require synchronizing two representations on every write. Migrate the
writers and readers together before changing the snapshot shape.

### Sending a message

The composer clears as soon as a message is submitted, so the chat has to hold
the text from then on. `submitMessage` in `src/hooks/localChatOutbox.ts` records
a *submission* in the chat before it returns, and one delivery per chat sends
them in order. A submission is in one of three states:

- `waiting`: behind an earlier message of the same chat.
- `active`: being delivered. Its step says what it waits for.
- `unsent`: refused, held or unanswered. Its text and reason stay above the
  composer until the user sends it again, moves it to the composer or discards it.

A submission leaves the list when the daemon accepts it. Each transcript shows a
message once. Only the message that opens an idle chat's next turn is drawn as a
user row while it is sent, and `inTranscript` marks the ones whose row the
transcript owns. An unsent card leaves its text out while that row is the latest
user message. Everything else waits in the [staging area](#staged-messages).

| Step | What it waits for | Can be taken back |
|---|---|---|
| `connection` | The daemon, for up to 5 seconds | Yes |
| `conversation` | A close or a compaction in progress | Yes |
| `history` | An ACP transcript being saved | Yes |
| `checkout` | The project folder check | Yes, unless a launch already shows its row |
| `starting`, `resuming`, `sending`, `queueing` | The daemon's answer | No, it may already have the message |

`SubmissionStatus` names the step after 500 ms and gives advice after 5 seconds.
These rules keep a slow or failed delivery safe:

- After every wait, delivery checks that the message is still its own to send. A
  message that was taken back, or whose chat was closed or stopped, is not sent.
- When a message fails, the ones waiting behind it become unsent too. Sending
  them alone would change the order.
- An error without a daemon error code means that nobody answered. The message
  may have run, so the card says so and nothing retries on its own.
- A retry gets a new id, so a late answer to the first attempt cannot settle it.
  The exception is a message sent with a request id (`submitLocalChatMessage`)
  whose answer was lost: its retry keeps the id, and the daemon deduplicates it.

`/clear` is refused while a message is on its way. Unsent messages stay with the
old conversation, like staged comments.

Submissions live in memory only. Quitting the app drops the ones the daemon
never accepted.

Code that sends without a composer message (gate chats, discussions and queue
recovery) calls `doSendMessage`, `doStartSession` or `sendOrRecoverTurn`, which
answer with a boolean. See
[Chat message delivery](../crates/gui/perf/README.md#chat-message-delivery) to
measure the waits.

### Opening a new chat

`openFreshChat` (`src/utils/chatVisibility.ts`) shows the tab before it knows
the chat's project and checkout. The tab is an `"opening"` pane: it has a
composer but no session, so nothing can be sent from it, and it is never saved.
`src/utils/openingChat.ts` runs the lookup and then puts a real session in the
same pane, with the draft. Closing the tab, switching project or retrying
retires the lookup, and a late answer is dropped. `OpeningChatWindow` names the
lookup stage after 500 ms and offers **Try again** and **Close tab** after 5 s
or a failure. Under All projects the picker comes first, and the tab after it.

### Staged messages

`PendingMessages`, above the composer, lists what the agent has not taken up yet.
`src/chat/staging.ts` owns the list. An acknowledgement never moves a message to
the transcript; only evidence that the agent took it up does.

| State | Meaning | Can be cancelled |
|---|---|---|
| `queued` | The daemon holds it for a later turn | Yes, with `QueueAction::Cancel` |
| `dispatched` | Handed to the provider, turn not started | No |
| `steering` | Handed to the running turn, not read yet | No |
| `uncertain` | The daemon cannot tell whether it arrived | Mark handled or queue again |

- `localChatDeliveredInputEvent` precedes the turn that takes up a queued message
  and carries its request id. `localChatSteeringInputEvent` marks where steering
  was read. Both add the user row at that position and remove the staged item.
- Cancelling keeps the item in place until the daemon confirms it. If the message
  has already been handed over, the row says so and stays until it is delivered.
- Identical texts are told apart by request id, never by text.
- If the event was missed during a reconnect, two looks at the queue that no
  longer list the message add its row at the current end of the transcript.
- ACP agents do not report when they read steering, so its row is placed when the
  agent accepts the handoff.
- When a turn ends without reading its steering, the text comes back as unsent.

`useDeliveryMotion` moves a delivered message from the staging area to its row,
and does nothing when the reader prefers reduced motion.

### What a closed tab leaves running

Closing a tab never deletes the chat. `src/hooks/localChatRelease.ts` ends its
provider session, and sending to the reopened chat resumes it. Switching tabs
and hiding the panel end nothing, and stopping a turn ends only that turn,
except that Claude has to end its session to stop one. Deleting a chat ends its
session at once.

| When the tab closes | Claude | Codex and ACP |
|---|---|---|
| Unused chat | At most two standby processes stay, five minutes each | Nothing was started |
| Launch in progress | The session ends as soon as it has started, and an unsent message is kept as unsent | The message is answered first |
| Idle | The session ends | The session ends |
| Answering, or messages queued | The turn is interrupted and the session ends; the daemon keeps its queue | Everything asked is answered first, then the session ends |

A Codex or ACP session also stays while a question or permission waits for an
answer, background work or an agent it started is running, or a message is
held by a disconnected daemon. Showing the chat again in any of these cases
keeps the session. An ACP agent that offers no resume keeps its session after
its first answer, because ending it would lose the conversation. Quitting the
app while a session still has work leaves it to the daemon, which replaces it
when the chat is next used and ends it at shutdown.

What each session costs differs. Claude and ACP have one process per session,
which ends with it. Codex sessions are threads on one shared App Server: ending
one unsubscribes the thread and closes its connection, and the server stays.

An error makes the chat give up on its session, and the next message starts
another. The daemon may still run the old one, so it ends with the tab too.

A close that fails is tried three times, five seconds apart. A close can also
reach the daemon while the session is still starting. The daemon then ends the
session once it has started and fails the launch, and the app closes any session
that starts after its chat was closed. `crates/daemon/tests/chat_lifetime.rs`
counts real agent processes over repeated cycles. Run it with `--nocapture` to
read their memory and the time to an answer.

### Keyboard focus in composers

Text inputs the user writes into (the chat composer, diff comment and inline
discussion composers) carry `focusKeepProps` and use `useKeepFocus`. They keep
focus until a pointer press, Tab, Escape or a shortcut moves it. A loss to
nothing (including WebKit's silent loss when a diff re-renders the slot an
annotation is projected into) is restored with the selection. When a focused
input unmounts, focus goes to its pane's composer. The composer textarea is
never disabled: an unusable composer blocks submitting, not typing, and its
draft lives in `composerDraftStore` so remounts keep it.

Only user actions focus a composer. Store actions that open or show a chat
raise `composerFocusRevision`; the active pane's composer takes it once.

Dev builds install a focus tracer (`src/utils/focusTrace.ts`). A composer
losing focus without a user action logs a `[FOCUS_TRACE]` warning with the
preceding `focus()` stack and chat-store change, and shows a badge;
⌃⌥⇧F (or clicking the badge) copies the trace as JSON.

### Moving between panes

⌘⌥ and an arrow moves the keyboard to the nearest visible pane in that
direction, or does nothing when there is none. `src/panes/` owns this:

- A pane is an element with `paneAttributes(id, view)`: the page, each
  `FloatingDetailPanel`, the run console, and the chat's transcript, composer,
  side column and chat list. The header and the rail are not panes; from there
  an arrow moves relative to the focused control. `data-pane-surface` groups
  panes that share one floating surface.
- `paneGeometry.ts` picks the target from the visible parts of the panes.
  Panes that lie equally near go to the most recently used one.
- `paneFocus.ts`, started by `AppShell`, tracks the active pane, returns to the
  control a pane last had, and falls back to the same row, its nearest
  neighbour, `paneEntry`, the open row, the first row, then the first control.
  Memory is kept per `view`: a page path, chat or record. Closing a pane
  returns to the pane it was opened from. An open dialog or menu keeps focus,
  and so does a pane whose panel is still sliding in.
- `paneStop` elements inside one pane, such as queued comments and the input,
  are visited by ⌘⌥↑/↓ before leaving the pane.
- The active pane has no ring or halo. `styles/focus-halo.css` lights its panel
  (`--pane-active-surface`) and makes the others look switched off: content at
  `--pane-rest-opacity` (0.6) on the chrome colour. The chat counts as one
  panel, and its transcript stays lit while the composer has the keyboard.
- Focus is a neutral fill, `--focus-tint`, or `--focus-field-tint` in text
  fields; never a border, and the accent only marks selection. Fills share
  `--radius-md`, and a selected row draws `--selection-bar`. Check colour
  changes in both dark ramps: the `(dynamic-range: high)` block in `tokens.css`
  replaces the SDR one on HDR screens.

List rows carry `listRow(id)`, or `openingRow(id)` when a press opens a panel.
`onRowsKeyDown` on the pane then gives every list ↑/↓, Home/End, ↵ and ←/→ to
fold. While a row is open, moving opens the next one. Lists with their own
roving focus reuse `rowMoveOf` and `moveRow`.

### Review gallery

The thinking lines gallery is registered in every build. Its sidebar icon
stays hidden until you press ⌃⌥⌘⇧G, which toggles it for the session:

- **Thinking lines gallery**: `/galleries/thinking-lines`
  (`src/pages/ThinkingLinesGalleryPage.tsx`) shows the chat thinking-line
  shaders (Shimmer, Uplink, Assembler) with the renderer's frame rate.
- **Dictation preview**: `/dev/dictation`, linked from the gallery, replays
  [dictation visuals](#dictation-visuals).

The flow player (`/dev/flows`) stays dev-build only.

#### Adding a machine part

A component ticket that adds a catalogue part should:

1. Add the part's drawing and scenarios as a `MachinePartDef` in
   `src/components/MachineDiagram/parts/<name>.tsx`, and list it in
   `MACHINE_PARTS` in `parts/index.tsx`.
2. Register the flow-spec kind with the same name in
   `src/components/MachineDiagram/flow/parts/`, and add it to `STARTER_PARTS`.
3. Add the part's frames to `__fixtures__/galleryParity.json`. Generate them
   from the catalogue reference, not by hand. `galleryUniversalStates.json`
   already covers every catalogue part. `parts/parts.test.tsx` checks the part
   against these frames, and also checks palette-only colours, text size,
   the labels-off silhouette, and that the registry matches the drawing.

The workflow parts (the Atlas's steps, run end and stations) each draw in a
fixed frame shape (`PART_FRAME` in `parts/frames.tsx`); `parts/frames.test.tsx`
keeps every registry port on the drawn outline inside the declared box.
Check a part by eye in both themes in the flow player or the Atlas; jsdom
doesn't apply the theme CSS.

The flow registry contains validation and compilation specs only. Keep shared
geometry and protocol state in plain `.ts` modules (for example,
`partGeometry.ts`, `parts/distributedGeometry.ts` and `parts/*Spec.ts`), so the
CLI validator never imports a drawing. `flow/drawings.ts` joins part kinds to
GUI drawings through `FLOW_DRAWINGS`; `flow/attachmentRenderers.tsx` joins
evidence kinds to renderers through `attachmentRenderers`. Custom kinds register
their schemas with `FlowRegistryContext` and provide their GUI tables separately
with `FlowDrawingsContext` or `AttachmentRenderersContext`, including the built-in
table when extending it. Missing drawings use the frame fallback; missing
evidence renderers show a diagnostic.

After changing the spec language, run `bun run build:flow-validator` in
`crates/gui` and include the regenerated `crates/cli/assets/flow-validator.js`.
The bundle freshness test checks the complete dependency graph for presentation
imports. Drawing-only changes do not require rebuilding this committed asset;
CLI builds do not need a JavaScript package manager.

## Frontend Stack

| Technology | Version | Purpose |
|-----------|---------|---------|
| React | v19 | UI library |
| React Router | v7 | Routing |
| Zustand | v5 | State management |
| Tailwind CSS | v4 | Styling (custom neural-pathways theme) |
| XYFlow React | v12 | Graph visualization |
| Vite | v6 | Build tooling |
| Vitest | v4 | Test runner |
| Specta | v2 | Type-safe Rust-to-TypeScript bindings |

## Tauri Backend

The Rust backend in `src-tauri/src/` provides:

- **~34 Tauri commands** (`commands.rs`) — each resolves the scoped `GraphqlClient`, calls a typed operation and converts the result to the GUI type
- **WebSocket client** (`websocket_client.rs`) — Phoenix channel for real-time sync
- **Local chat harness manager** (`local_chat/`) — shared Claude/Codex runtime
  adapters and normalized live event delivery
- **Project config** (`project_config.rs`) — multi-project management

### Shared configuration forms

Settings includes Providers & Models, Connection and Observability forms for
this machine's `config.toml`, alongside existing Chat, Appearance and Updates.
Project creation remains in its dedicated UI. `daemon.toml` and daemon lifecycle
management are outside these forms.

File-backed forms keep drafts until Save or Discard, validate inputs, and protect
unsaved navigation. Reads return credential-presence flags and environment
variable names, never stored keys or environment values. Credential changes use
explicit keep/replace/clear operations. Provider API-key fields additionally
support moving an existing inline key to the OS credential store. New provider
API keys default to OS storage; `api_key_secret` references are persisted instead
of plaintext. Keychain/Secret Service reads and writes run on blocking workers,
and settings reads return the configured storage source without reading keys.
Locked/missing stores fail explicitly. Environment override indicators describe
the GUI process, not a remote daemon's environment. Endpoint URLs containing
credentials, query parameters or fragments are hidden rather than exposed.

Saved provider profiles, endpoints, models and API keys apply to new local
chat/title requests and daemon executions without restart. A confirmed GUI save
refreshes provider pickers for not-yet-started sessions; active sessions retain
their catalog and owned runtime configuration. Each new request reads a coherent
file snapshot and resolves its selected credential while holding a shared config
lock, so replacement cannot delete an old entry midway through request capture.
Malformed/unreadable config fails new requests and catalogs explicitly, while
existing sessions continue; fixing the file permits recovery on the next request.

Backend connection and telemetry settings still require a GUI restart. Binary,
skill and shell-environment discovery also stay startup-scoped. Saving never
restarts a process or replaces an active chat runtime. The daemon refreshes
custom-provider readiness advertisements on its existing 30-second heartbeat.

The shared configuration writer preserves unknown keys and existing comments
when patching known settings, atomically replaces the file with private Unix
permissions, and coordinates application writers through an advisory lock and
loaded-file revisions. Stale writes require reload and reconciliation. This
assumes the user configuration directory is trusted. External editors do not
participate in the lock: edits are checked before activation, but an editor can
still race the final filesystem replacement. Atomic visibility is provided;
power-loss durability of the directory entry is not guaranteed.

### Inline discussion model selection

Settings → Diffs & code editor → Inline discussions follows the main conversation by default.
The Diffs & code editor section groups code themes, diff presentation, file-link
editor selection and inline discussions; Appearance retains the application theme.
A dedicated configured provider/model can be saved independently of main chat
settings, along with the reasoning effort and speed tier supported by that
provider's harness and selected model. Selecting Custom model reveals provider,
model, effort and speed together on a second row below Answer using. Dedicated
personality/output-style preferences are discarded; follow mode continues to
inherit the main conversation's style. Options use the shared
catalog helpers. Model changes clear incompatible optional choices; stale saved
choices block requests. Follow mode inherits the main conversation's model options.
Permissions are not a model option: a discussion follows its chat's.
Native Claude request options are normalized by the adapter: effort values use
its supported allowlist and output-style identifiers retain their case. Inline
style, speed and hook restrictions share one JSON settings argument. This
does not change the CLI workflow-step reasoning-effort policy. The comment
dialog and anchored thread omit routine provider/model labels;
an inherited unset model is resolved from the catalog default and sent explicitly.
User questions appear in right-aligned themed bubbles; assistant replies retain
left-aligned Markdown. Each pending turn shows the shared thinking indicator
using the Appearance preference, including asynchronous setup and follow-ups,
until response text arrives or the request terminates. Unavailable providers,
stale models and invalid saved choices
block discussion requests with recovery instructions rather than switching
providers. Provider catalogs refresh after a confirmed provider settings save.

Each question captures its provider/model before asynchronous runtime setup.
Changing settings leaves an outstanding reply on its captured runtime; the next
question, including a follow-up in the same thread, uses the new setting with
the original code snapshot and conversation history. Inline requests retain the
native read-only policy and the mounted session/worktree's lifetime.

### Dictation sessions

`crates/dictation` owns the microphone and one dictation session at a time.
`src-tauri/src/dictation.rs` exposes it:

- `startDictation(sessionId)`, `stopDictation(sessionId)` and
  `cancelDictation(sessionId)`. Create the ID with `crypto.randomUUID()`. Starting
  while a session is active returns `busy`. Stopping or cancelling an ended
  session does nothing.
- `events.dictationEvent`, with the `session_id` and a `status`, `partial`,
  `final` or `error` update. Subscribe before starting. The last event of a session is its
  only `final`, `error` or `cancelled` status, and nothing follows it.

- `dictationVoice(sessionId)`, with the latest `VoiceFrame` while the session
  records and nothing otherwise. See [dictation visuals](#dictation-visuals).

A denied or missing microphone and a failed engine arrive as `error` events, not
as a failed start. A `partial` replaces the previous one. A `final` with empty
text means that nothing was said.

Remember the draft in which a session was started and insert its `final` text
there, whichever chat is on screen. Never send it. `verification/dictation`
models this contract.

`src/dictation/` does this for the chat composer and every comment editor:

- `dictation.ts` runs the one session, keeps the place of its transcript while
  the draft is edited, and writes the transcript to its `Draft`. It has no access
  to sending, steering or submitting. `draftEdit.ts` holds the text arithmetic.
- `drafts.ts` names every text that can be dictated into: a chat's message, a
  comment on a passage or on code lines, the edit of a pending comment, a question
  in a discussion, and a GitHub comment or reply. A session belongs to one draft,
  so two editors in the same chat never get each other's words. Comments and edits
  stay in memory when their editor closes and return when the same passage, lines
  or comment is opened again. Submitting clears them and cancels a dictation into them.
- Text typed at the captured caret stays before the transcript. A captured
  selection is replaced unless the user edited inside it, in which case the
  transcript follows their text. Nothing is inserted while an input method is composing.
- Leaving a chat, closing a comment editor or hiding the panel stops the recording, so the microphone is
  never open out of sight, and the transcript still reaches the original draft.
  Closing the tab, deleting the chat and Escape cancel instead.
- `ChatWindow/DictationStage.tsx` shows the time, the words so far, Cancel and Stop
  inside the composer. `ChatWindow/CommentDictation.tsx` shows a lower one, and the
  microphone button, in comment editors. `dictation.css` keeps their places in every phase, so the
  clock and "Transcribing…" never wrap the words again or move the draft.
- `useDraftDictation.ts` connects a text box and its keys. `DICTATE_SHORTCUT` (⌃⇧D)
  records while held. On a selected passage or on diff lines, `dictateSelection`
  opens their comment editor and records into it, unless an editable field has
  focus. The release counts even before the editor is shown. Escape cancels the
  recording first and closes the editor only when pressed again. The shortcut has
  no ⌘ because macOS does not report the release of other keys while ⌘ is down.

`src/test/dictationDesk.tsx` drives the real composer with simulated session events.
`dictation.property.test.tsx` compares random sequences of edits, tab changes,
cancellations and late results with drafts spliced by the test.
`src/test/commentDesk.tsx` and `comments.property.test.tsx` do the same for several
comment editors that open, close and submit. `comments.test.tsx` and
`codeComments.test.tsx` select passages and lines in the real views.

The microphone is requested only after a start and is released before
`stopDictation` or `cancelDictation` returns. A page reload and closing the
window cancel the session. Audio and transcripts stay in memory; do not log them.

The recognizer is the [installed](#dictation-model-download) Parakeet model, run by
sherpa-onnx inside the app and without a network:

- Without an installed model a session ends with `recognizer_unavailable` before
  macOS asks for access. The model is looked up at every start, so a finished
  download needs no restart.
- `transcriber.rs` has one engine thread that owns the model. It loads the model
  while the first session already records, and unloads it after five minutes
  without a session. A failed or panicking model ends the session with
  `recognizer_failed` and is loaded again for the next one.
- Parakeet takes a whole utterance at once. Previews transcribe the audio so far
  again, at most half of the time. Audio is divided at its quietest moment
  after 8 to 20 seconds, so a preview or the last words take about a second. The
  division depends on the audio alone, which keeps the transcript the same
  however the audio arrives.
- A decode cannot be interrupted. Cancelling ends the session at once and discards
  its result, and the next session waits for it to return.
- `voice.rs` raises quiet audio to the level the model expects, and discards up to
  three words heard where nobody used their voice, since the model hears
  "Thank you." in noise. A whispered command that short is lost too.

`sherpa-onnx` is linked on macOS only, as prebuilt static libraries that its build
script downloads. Releases fetch and check them with `scripts/fetch-sherpa-onnx.sh`.
Change the version there, the two checksums and the files in `src-tauri/licenses`
when updating the crate.

macOS needs `NSMicrophoneUsageDescription` (`src-tauri/Info.plist`) and, in signed
releases, the audio input entitlement (`src-tauri/Entitlements.plist`).
`scripts/check-macos-microphone.sh` checks both in a packaged app. An app started
from a terminal uses the terminal's microphone permission.

#### Dictation visuals

Audio stays in Rust. `crates/dictation/src/spectrum.rs` sums up each thirtieth of
a second of the 16 kHz audio, before recognition, as a `VoiceFrame`: the loudness,
64 bands from a 512-sample FFT and the change since the last frame. The session
keeps only the latest frame and skips one rather than wait. `voiceFeed.ts` asks for
the next only after the answer, so a slow page misses frames and nothing queues.

`src/dictation/aurora/` draws them with a scene in the thinking lines' renderer
(`RendererScene` in `ThinkingLine/renderer.ts`), which has one WebGL2 context and
one frame loop for all chats:

- `landscape.ts` turns frames into the height of each column and two seconds of
  history. Loudness decides how high the hills are, and the bands, compared with
  the strongest, decide where. So equally loud pitches are equally high, and two
  at once make two hills. Silence settles, and then nothing is drawn after the
  recording ends.
- `shaders.ts` draws the dots. The energy of a band decides how bright and large
  they are, flux flashes along the crest and throws dots off it where the voice
  has energy, and the history dims the trail that a falling hill leaves.
- `words.ts` compares each preview with the last. Only words that are new get
  grains (`flights.ts`), and capitals or punctuation do not make a word new.
- `AuroraWords.tsx` sets the words as ordinary text and fades each in as its
  grains arrive. With reduced motion or without WebGL2 they appear at once, with a
  level of five steps.
- `palette.ts` derives the colors from the accent the renderer reads off the page.
  The accent decides hue and chroma and the theme decides lightness, so every
  accent has at least 3:1 contrast with the composer. A new accent or theme shows
  at once, also in a still picture.
- `tuning.ts` has the density, glow and smoothing.

`/dev/dictation` plays recorded voices and scripted previews through the same
components, without a microphone, model, provider or network. Its time advances in
fixed steps with a fixed seed, so a moment always looks the same. The controls
change the look, and `tuning.ts` is where to keep one. **Original Aurora** has the
colors from before they followed the accent. The theme and accent there live in
`stores/appearancePreview.ts` and never change the settings.

`crates/dictation/tests/voice.rs` makes the voices with the production analysis;
after changing it run
`forge test -p vertebrae-dictation --test voice -- --ignored write_the_preview`.

From `crates/gui`, `bun perf/dictation-pictures.mjs` compares pictures of listening,
speech, single and simultaneous tones, their trails, forming words, wrapping and
the end with those in `perf/dictation-pictures`. It needs Chrome on macOS and does not run in CI. After an
intended change run it with `--update` and look at the pictures.

### Workflow step harness selection

The step editor (`components/StepPanel/StepForm.tsx`) sets a step's optional
`harness` when creating or editing it. `StepInspector.tsx` displays the stored
choice, or `Sacrum default` when it is unset. The
selector values are the generated `StepHarness` contract: `claude`, `codex`,
and `typesafe`. Model and request settings remain separate step configuration.

### Session directives

`StepInspector.tsx` displays session directives
(`inspector/routeSessions.ts`); the step editor changes them, as described in
[Control-flow step editors](#control-flow-step-editors). Route decisions carry theirs in the opaque
`route_config`; other steps' transitions carry theirs in the pipeline
summary's `transition_sessions`, keyed by destination step id. A route step
lists each rule and the default with its target and session mode
(`new (implicit)` when the decision has no directive). Every other step tags
each transition that carries a directive with its mode, plus the continued
step when it is not the destination. An `llm_inference` step shows a
Conversation section: the route decisions and transitions that enter it, and
those that resume or fork its conversation into another step, including an
`inter_workflow` decision (named by its destination workflow) and a
`wait_children` step whose children fork it (`fork → children`). A
`wait_children` step shows a Children Session section with its fork source. The
workflow's route and `wait_children` steps are loaded with `useSteps`, which
shares `useStep`'s per-step query cache so realtime step updates reach both.

### Control-flow step editors

`components/StepPanel/` edits `route`, `wait_children` and `human_input` steps
and the session directive on each transition. Sacrum still owns validation; the
client repeats only the checks it can point at a field, and `serverErrors.ts`
maps the rest of Sacrum's messages back to the rule or transition they name.

- **Routes.** `routeConfig.ts` reads a `route_config` into the builder only when
  writing the result back gives the same JSON. Nested or negated conditions fail
  that test and stay in the JSON editor, unchanged. Picking a destination adds
  it to **Next steps**; removing a rule leaves its transition in place.
- **Conversations.** `stepGraph.ts` decides which steps may be resumed or
  forked: `llm_inference` steps on a compatible harness and provider. Route and
  transition pickers and the `wait_children` fork share it.
- **Write order.** Sacrum checks a route against its stored transitions, so
  `step_service.rs` writes new transitions first and the configuration second.
  A failed edit restores the earlier transitions, and a failed create removes
  the unfinished step.

The rail calls the Atlas page **Workflows**; the code keeps the Atlas name.
The Atlas Graph has one renderer: the shared machine-flow path
(`adapter/buildMachineFlow.ts` → `useLaidOutFlow` worker/cache →
`AtlasMachineScene`), hosted by `ScopedMachineGraph.tsx` for a factory scope and
by the zoom-expanded `FactoryOverview.tsx` without one. The legacy ELK Graph
(`layoutFull`, `StepNodeGeo`, the Map⇄Graph morph) and its
`VITE_ATLAS_MACHINE_GRAPH` rollback toggle are gone; `WfBox` now draws only Map
cards and factory nodes. `adapter/README.md` documents the adapter, its
structural key and the presentation boundary.

`WorkflowAtlas.tsx` loads the scoped route steps with `useSteps` and passes
their `route_config`s to both the Graph adapter and `buildAtlasModel`. In the
Graph each route decision keeps its own port and rail, labelled with its
session directive; other steps' transitions carry `<mode>` or
`<mode> · <step>` labels. Directives are part of the adapter's structural key,
so a directive change re-lays out the Graph. On the Map, aggregated handoffs
carry condition chips, and route labels are part of `layoutKey`.

Sacrum's `step_transition_created`, `step_transition_updated` and
`step_transition_deleted` events carry the full edge, including its label and
session directive, so the summary reducer and the per-step `steps.byId` cache
apply them without a refetch. Step events carry no outgoing edges
(`StepChangedEvent.includes_transitions` is false for realtime payloads), so
they never replace the cached `transitions_to` / `transition_sessions`; edges
change only through transition events. The StepInspector sends
`transitions_to` only when the user edited it, because `update_step` replaces
the whole outgoing set.

`usePipelineSummarySync` (mounted in `GlobalListeners`) applies realtime
events to the cached summary even while no Atlas surface is mounted; the
summary is cached with an infinite stale time, so returning to the Atlas would
otherwise show it as it was when the Atlas was left. A summary fetch that
overlaps an event which changed the cache is retried, at most
`MAX_SUMMARY_FETCH_ATTEMPTS` times.

Hovering on the Atlas is a quiet trace. In the Graph (`useAtlasPresentation`)
hovering or focusing a workflow, step or rail lights it, its incident rails
and their other ends, and dims the rest; the Connections panel lists the
traced rails by direction. On the Map, hovering a workflow card lights its
handoffs in their in/out colour (white entering, accent leaving) and dims
unconnected cards; the board carries the mode as `trace-wf`. In both views
hovering an inspector transition row emphasises that single edge at full
contrast.

The Kanban board is the Atlas's third view (Map | Graph | Board), not a page of
its own. It is offered only while a factory scope is selected, because its
columns come from the scoped workflows' `kanban_column` values, the same values
the map uses as phases. `KanbanBoard` takes the scope from the Atlas factory
filter and replaces the pan/zoom canvas; clearing the factory returns to the
factory overview in Map view.

After changing the Rust Tauri types, regenerate bindings with
`bun run generate:types` and keep `src/bindings.ts` limited to the reviewed
contract changes.

### Run history in local chat history

The maximized chat sidebar lists the current project's TaskRuns from one
project-scoped, paginated query (`getTaskRunHistory`, Sacrum's
`projectRunHistory`), cached under `queryKeys.taskRunHistory` per project
generation, completed filter and debounced search. The initial load is one
request whatever the project's task count, and collapsing and expanding chat
reuses the cached pages (kept 30 minutes after the sidebar unmounts). **Load
older runs** fetches the next page from the cursor captured with the previous
page. `task_run_changed` events update, add or (under the completed filter)
drop cached entries; a run whose task no cache knows reloads that list, and a
websocket reconnect reloads loaded pages. The live task list overrides page task
titles, completion and archival between fetches. This cache is separate from
the per-task `taskRuns.byTask` entries, which task-list hydration seeds with
only the active run, so those partial snapshots never stand in for history.

The task list's current active-run projection also supplements the loaded
history pages. This keeps an open epic, ticket or task's active run available
even when more recently updated history pushes it past the first page, or the
history request fails. Matching run IDs are deduplicated by update time; newer
history snapshots win over stale active projections. Search, completion,
archival and project scoping apply to both sources. History loading and errors
are announced inline, with an explicit read-only retry on failure; existing
rows remain available during recovery.

#### Runs on other computers

Run history, status, logs and artifacts come from Sacrum, so a run is readable
from any computer signed in to the account, with or without a checkout of its
project. Each row and run pane names the location that executes the run, using
the owning daemon's name from the account's fleet, or a short location ID when
the fleet does not list that daemon. A run without a recorded owner shows no
location. The task's requested location is never used in its place.

Sacrum records the owner once per attempt. History and log pages include it as
`actual_location_id` and `actual_daemon_id`, but realtime rows and task
projections do not. `withKnownOwner` keeps a known owner when such a row
arrives, and an executing run whose owner is still unknown reloads its history
list. A Sacrum release without these fields still serves history and logs: the
client repeats the read without them, and runs show no location. Likewise, runs
list no artifacts when Sacrum does not offer a run's artifact links.

**Chat list filters** lists the locations of the loaded runs once there are at
least two. Choosing one hides chats, which belong to this computer, and runs
elsewhere. The filter covers loaded pages, so **Load older runs** stays
available while it is on. It lasts for the mounted sidebar and does not carry
over to another Sacrum connection.

A run pane lists the artifacts attached to the run and its steps through
`getRunArtifacts`, cached under `queryKeys.artifacts.run`. Artifact and
artifact-link events of the same project reload that list. Opening one reads it
with `getRunArtifact`, which requires the run to link it, because project
lookups cover only project and task attachments. Reopening a run
reads its newest log page from Sacrum and merges live log events by ID, so
progress made while the GUI was closed appears once.

#### What a run did

`useRunHistory` reads a run's step executions and the child runs each one
started, and `useStepEvidence` reads what one execution ran with: its rendered
config and prompt, provider session, routing and artifact versions. Both take an
`AutomatedConversation`, one of the two variants in `chat/conversation.ts`. The
run pane's **Runs and steps** panel shows both.

Sacrum records this when the step runs, so never fill a gap from the current
workflow. Each evidence field is `recorded`, `not_applicable` to the step type
or `not_recorded`. Every read covers all pages and replaces the previous one as
a whole. Events and reconnects only start the next read, as the
[RunHistory model](../crates/gui/src/query/model/README.md#runhistory) checks.

##### Moving between runs and steps

**Runs and steps** in a run pane floats over the transcript, which makes room for
it in a wide pane. In a narrow one the panel covers the lower half. Opening a run
from a ticket or a deep link opens the panel too. It lists the runs of the task,
every visit to a step, the run that started this one and its child runs. Closing
it, with Escape for instance, puts focus in the transcript.

Choosing one moves the pane there. **Back** (⌘[) returns to the place before,
with the same step selected, the row that was used focused and the transcript at
the same message and offset. `chat/runNavigation.ts` holds the selected visit and
this trail in the pane. They are not saved with the workspace.

- Identify a visit by its execution ID. Step names repeat when a workflow loops.
- A `ReadingPosition` names a visit and a message, never pixels from the top,
  because older logs load above it and another run unmounts the transcript.
- A jump loads older logs until the whole step is there. A new choice, or
  scrolling by hand, drops a jump that is still loading.
- A step without logs, such as a route, is selected without moving the
  transcript.

The [RunNavigation model](../crates/gui/src/chat/model/README.md#gate-chats-streamed-text-and-run-navigation)
checks this against runs of the real pane.

#### Artifact versions

An artifact keeps its ID while steps and edits replace its content. What the
inspector shows therefore depends on where it was opened:

| Opened from | `ArtifactSource` | Shows |
|---|---|---|
| A ticket, the Artifacts page or a link | `project` | The latest version, editable |
| The artifact menu in a run pane's header | `run` | The latest version, through the run's link, editable |
| **Wrote 1 artifact** beside a step of a run pane, or under it in **Runs and steps** | `execution` | The version that step wrote, read-only |

`StepArtifactsMenu` and `StepVisitDetails` list the versions in the step's
evidence. A finished step without any says that none was recorded: Sacrum cannot tell a step that wrote
nothing from one that ran before versions were recorded, so never offer the
latest version in its place. A read that failed says so instead.

`useArtifactVersion` reads one version with `getArtifactRevision` and rejects an
answer that names another producer. Versions are cached under
`queryKeys.runHistory`, apart from `queryKeys.artifacts`, whose entries every
save and artifact event replaces. A version has no `logical_name` or metadata,
because those belong to the current link. Its filename decides how it is shown.

The transcript has only the steps with logs. **Runs and steps** has every visit,
so the artifact of an answered gate is there.

#### Work at other locations

**View work** in a task's properties and in a run pane opens
`/daemons/locations/:locationId/projects/:projectId/tasks/:taskId`, the
read-only **Changes** and **Conversations** of the task at the location that holds
it. The link needs a resolved or recorded location ID; the requested location is
never used. The page shows this for the task's own location too, by the same
route through Sacrum.

`useRemoteWorkspace` reads through `readRemoteWorkspace`, keyed by connection,
location, project, task and view. It has no placeholder and no local fallback, so
an offline or slow location shows that it did not answer. Leaving the page or
view aborts the request and drops the answer. The content is a snapshot: the page
says when it was read and has **Refresh**. When a refresh fails, the location's
earlier answer stays with a warning.

Going back reopens the task and the run that were open where **View work** was
chosen, with the run's step, trail and reading position. The link keeps them in
memory under the key of the history entry it leaves (`utils/workReturn.ts`), and
the work page's history state names that entry. `useReturnFromWork` compares the
two after a page change, so the page's **← Back** and the webview's own Back work
alike, and going to the same page in another way reopens nothing. Each is read
again: a task or run that is gone says so in its pane, and a run without the step
says that the step is gone. A webview reload forgets them.

Transcripts render without `ChatSessionContext` or a project root, because a
session ID, tool call or file path from another computer must not resolve against
this one. `change_scope` still limits the local chat list to this installation.

### Completed conversations in local chat history

The maximized chat sidebar hides conversations associated with a ticket or task
whose canonical `completed_at` is set. General chats and conversations whose task
metadata has never been available remain visible. **Show completed** restores
these rows with a completion check icon beside their association icons; its preference lasts for the mounted sidebar.
Search and keyboard navigation operate on the visible rows, and empty ticket
groups disappear. A filtered-empty view offers Show completed.

Completion changes only history visibility: an open conversation remains mounted
and a running conversation continues. Explicitly revealing a conversation enables
Show completed and expands its ticket group. The history drawer loads completion
and exclusion metadata for the displayed project. Catalog and task changes update
that project even while another project is selected. Task titles and paginated
run history use the displayed project's ID and connection identity. An open run
tab keeps that identity for its title, status, trace and execution logs.
Reconnecting refreshes retained title indexes after the account join succeeds.
Unknown-project chats stay visible without fetching task metadata.

### Local Chat Harnesses (`src-tauri/src/local_chat/`)

Local chat owns session lifecycle and UI options; it owns no provider wire
protocol. The composer picker is provider → model: the built-in Anthropic and
OpenAI choices run on the `claude` and `codex` harnesses, and each
`[providers.<id>]` entry on those harnesses (read from config.toml for new sessions) is an extra choice whose model list is exactly its configured
`models`. `LocalChatHarnessCatalog.providers` carries these choices, the
session stores `providerId`, `create_local_chat_session` and title inference
receive `provider_id`, and saved chat defaults are keyed by provider. Both providers are built through the shared `HarnessRuntimeFactory`
from `vertebrae-harness` (see
[Architecture — Harness Modules](architecture.md#harness-modules)), so
`src-tauri` depends on `vertebrae-harness` and `vertebrae_core::session` and
never on the adapter modules directly.

| Module | Responsibility |
|--------|----------------|
| `harness.rs` | `LocalChatHarness` trait, catalog, model/reasoning options |
| `harnesses/claude/` | Claude startup capabilities, model catalog, session creation |
| `harnesses/codex/` | Codex model catalog and session creation |
| `harnesses/shared.rs` | `LocalChatHarnessEventSink` — translates `HarnessEventV1` into local-chat events; `LocalChatControlSink` for approvals |
| `permissions.rs` | Permission-mode translation and the `vtb-gate` prompt bridge |
| `gate.rs` | `LocalChatGateBinding`, the hidden gate protocol instructions (draft or whole-artifact), and the bound `vtb gate` / `vtb artifact add` command check |
| `manager.rs` | Session registry and pane/session bookkeeping |

#### Conversation speed-tier restoration

An explicit fast/default `selectedSpeedTier` is authoritative. Missing and null
mean “current tier” (Rust's optional field normalizes missing to null). Without
an explicit tier, replay and live session-init
metadata recover the normalized requested tier, or the provider-reported active
tier when requested intent is absent. Recovery never overwrites a selection
made while replay is pending. Provider defaults apply only to empty new chats;
existing conversations do not inherit a changed global speed default.

For an unknown local tier, replay searches older pages for the latest known
root-conversation setting without adding those messages to the visible window.
This can require reading the full history for legacy conversations. The composer
waits for initial recovery before resuming with an unknown tier. Recovered
settings are persisted and used for the next resume and outgoing turn.

Codex maps app-server `serviceTier` and rollout `thread_settings_applied`
(`thread_settings.service_tier`) / `session_configured` metadata: `priority`
means fast, and `default` means default. These are requested configuration, not
confirmation of the tier serving a turn. Copied settings with a different
`thread_id` are ignored. Old `turn_context` records carry no service tier.
Claude recovers a reported `fast_mode_state`: on means fast, off/cooldown means
default; a separately known fast request survives temporary fallback. Missing
or unsupported metadata remains unknown. Neither adapter infers a confirmed
tier from model capability or request settings alone. Historical provider files
that never recorded a tier cannot reconstruct it.

#### Built-in local-chat model menus

`vertebrae_harness::curate_local_chat_models` owns picker selection policy:
Anthropic Fable, Opus, Sonnet, Haiku; OpenAI Astra, Sol, Terra, Luna. Each
family contributes its newest numeric version, with family rank taking priority
over version. Aliases and unranked families are absent from new choices.
Equal versions prefer an undated ID, then the newest dated snapshot; lexical
ID and serialized capability metadata break remaining ties deterministically.
Capabilities stay attached to the selected row and are never merged.

Claude IDs, labels and capabilities come from the shared adapter's
`DEFAULT_CLAUDE_MODELS` and `builtin_claude_model_capabilities`. Add confirmed
IDs there, update model-specific capability rules with provider evidence, then
run the harness and GUI catalog regressions. Do not add another GUI model list.
Fable 5.2's `claude-fable-5-2` ID, fast-mode capability and 1M context window
were verified against Claude Code 2.1.322 metadata on 2026-11-12; a live
first-party response confirmed that exact ID and window. Catalog presence
still depends on the existing CLI readiness check; account-specific rejection
is reported by the provider when a request runs.

Codex keeps the raw app-server discovery catalog (all pages, hidden models
excluded) or bundled fallback, then applies the same menu policy at the
local-chat projection. IDs and capabilities remain provider-supplied. Codex
0.167.2's live `model/list` and bundled catalogs both contain `gpt-6-astra`, `gpt-6.1-sol`,
`gpt-6.1-terra`, and `gpt-6-luna`. The `default` sentinel remains a no-override
choice; the composer displays it once through its default/current-model row.

Picker filtering never removes legacy execution support or changes active or
resumable conversation IDs/history. An obsolete saved default for a new chat
stays visibly unsupported and requires choosing an available model or resetting
to the default; it cannot silently switch families. Settings and dedicated
inline discussions likewise show stale choices and request recovery. Custom
providers bypass built-in curation and retain their configured model IDs/order.

#### Gate chats

The **Resolve** action on a waiting `human_input` gate opens a local chat
bound to the gate's run and step (`ChatSession.gate`, persisted in the chat
index), so Resolve reopens the same chat. A new gate chat passes
`CreateLocalChatSessionInput.gate`; `session_developer_instructions()` appends
the gate protocol, built from the waiting execution's rendered config, after
`chat_developer_instructions()`, and each harness maps the result into its
native additive instruction mechanism. The chat opens with a hidden turn so the
agent speaks first; turns wrapped as hidden never appear in the thread. The
manager binds the gate in the `PermissionBridge`, which approves exactly the
bound `vtb artifact add` submission without a prompt on both the Claude socket
and harness control paths; every other command still asks.

`useGateChatSync` (mounted in `GlobalListeners`) keeps open gate chats in step
with their runs. A TaskRun or StepExecution update for a bound run re-reads
its trace, and `deriveGateChatStatus()` sets the runtime `gateStatus` phase
shown above the thread: drafting, rejected (attempt n), under review, accepted
once a route after the submission moves the run to another step, and closed
when the run stops, fails or finishes. When the review loops back, the run
waits at the gate with a new execution; `refreshGateChat()` sends a live chat
`refresh_gate` as its own turn once the chat is idle. The canonical binding
carries the revision (attempt and the new execution's handoff as the verdict),
so the hidden turn opens with `[Vertebrae evaluation]` and the agent explains
the rejection. `refresh_gate` sends nothing when the chat is already bound to
that execution, which makes duplicate updates inject one turn. A chat with no
running session is rebound in place and gets the verdict in its developer
instructions when it resumes; a chat whose gate no longer waits resumes
unbound.

A draftable gate (Sacrum's `HumanInputStepConfig.draftable`) is resolved
through its durable draft. The canonical binding carries `draftable`, the
waiting execution's draft and the schema `fields`; the protocol records answers
with `vtb gate set|show|submit`, which the bridge approves for the bound
execution instead of `vtb artifact add`. `useHumanInputDraft()` reads the draft
keyed by the execution's realtime `draft_updated_at`, so every draft change
re-reads Sacrum's missing/invalid/complete report rather than deriving it.
`GateDraftProgress` shows each field under the status bar. `useGateSteering()`
counts the user's completed turns since the draft last changed, the gate was
re-entered, or the user chose Keep going; past the Settings thresholds (`uiStore`
`gateSteeringThresholds`, default 3/6/9) it sends one hidden `[Vertebrae
steering]` turn per stall, then `GateSteering` renders the remaining fields as
a `GateAnswerForm` (recorded with `setHumanInputDraft`, then reported in a
hidden `[Vertebrae form]` turn) and finally a Keep going / Stop this run card.
`HumanInputGate` offers the same form as Answer directly. Forms retain dirty
edits across draft refreshes; untouched fields follow the durable values. An
edited chat form stays open until recorded, Keep going is chosen, or its waiting execution changes.
Submission cards use the snapshot returned by `vtb --json gate submit`, rather
than reconstructing answers from chat commands; older results without that
snapshot remain ordinary tool output. When Resolve finds
the bound chat's session gone, `resolveGateInChat()` detaches that chat and
starts a new one whose protocol includes the current draft.

### Opt-in OpenTelemetry collection

The GUI reads telemetry settings from `[observability]` in the shared
`config.toml` file at startup. Exporters remain off by default. When the local
SigNoz OTLP HTTP NodePort (`30418`) is reachable from the host at `localhost`,
add:

```toml
[observability]
enabled = true
endpoint = "http://localhost:30418"
protocol = "http/protobuf"
signals = ["traces", "metrics", "logs"]
subsystems = ["local_chat", "claude_code"]
level = "info"
capture_message_content = true
```

`protocol` can also be `grpc` (the local cluster exposes it on NodePort
`30417`, or a standard collector listener uses port `4317`). HTTP/protobuf uses
the configured base endpoint and sends each signal to its OTLP path. `signals`
accepts `traces`, `metrics`, and `logs`;
`subsystems` accepts `local_chat` and `claude_code` for the current
instrumentation. Restart the GUI after changing this file. Message bodies are
off by default. Setting `capture_message_content = true` includes message text
in traces, capped at 32 KiB for each human input message and cumulatively across
each assistant turn; set it to `false` to retain message metadata without text.

Live Claude input events and human messages reconstructed from JSONL transcript
pages include session, thread, turn, source sequence, timestamp, and origin
attributes. The `local_chat.send_message` span records whether Claude accepted
the write and the terminal turn outcome. Each live Claude text delta is added
to that span as a `local_chat.inference_delta` event, correlated by `turn.id`.
Delta events carry the normalized event and stream IDs, event and provider
sequence numbers, timestamp, session/thread/turn/run IDs, message item ID,
tool-call and parent-tool-call IDs, and provider resume ID when available. With
content capture enabled, `message.delta` contains the delta text until the
32 KiB per-turn cap is reached; afterward the event retains its metadata and
marks content as truncated. A turn records at most 2,048 delta events;
`inference.delta_count` and `inference.delta_events_dropped` on the send span
make the count and any cap visible. Reasoning deltas are not captured as chat
text. The message event counter uses only fixed origin and outcome labels.

Adding a provider therefore means adding a `harnesses/<provider>/` module that
supplies the model catalog and session creation. Event translation stays in
`harnesses/shared.rs` because it works on the neutral `HarnessEventV1` stream.

The manager's session registry is authoritative live ownership and is
intentionally transient. `close_all_sessions()` is awaited before a project
switch and during Tauri exit; it interrupts active turns, fails pending
permission controls, closes provider transports, and delegates bounded
process-tree reaping to the provider harnesses. Registry entries are dropped
once close is initiated, including when a close times out or fails, so a later
create for the same conversation id is not blocked by a ghost owner. Project
switches do not delete chat history or provider resume IDs, so the next
project-scoped view can start a fresh provider session and resume durable
conversation state when supported.

Codex chat sessions run as threads on Codex's machine-wide managed App Server
daemon (`codex app-server daemon`), shared with the `vtb-daemon` and the
user's own Codex clients. Each live GUI session holds its own connection, so
the harness contract keeps one lossless notification receiver, one
root-thread identity, and one session-specific event/control sink per
connection; closing a session interrupts its active turn and sends
`thread/unsubscribe` rather than terminating a process. The GUI never stops
or restarts the daemon.

The GUI and daemon have separate lifecycles. GUI exit and project switching
close only the GUI's registered local-chat harnesses; they must not stop the
installed `vtb-daemon`. Daemon-owned Codex/Claude cleanup is performed by the
daemon when its own step, project, or process lifecycle ends.

### Chat event delivery and replay

Live chat and trace replay share one normalized stream:

- **Live** — the harness event sink emits `LocalChatEvent`s over Tauri; the
  frontend reduces them in `src/stores/chatStore.ts` and `src/hooks/useLocalChat.ts`
- **Replay** — `SessionLog` rows with `format=harness` are projected by
  `src/types/conversation.ts` (`parseSessionLogs`) through the canonical
  harness projection, producing the same events the live trace showed. Local-
  chat transcript replay is requested through the neutral Tauri command and is
  discovered/parsed by the provider harness crate; the frontend receives only
  serialized `HarnessEventV1` records.

### Realtime session-log pacing contract

Live session-log notifications are a UI delivery contract, not the durable
record. The websocket continues to deliver individual `SessionLog` records;
the frontend queues them in the session-log store and applies them in ordered,
bounded batches. Created records append, updated records upsert by `id` or
`logical_key`, and the record's existing ID, execution ID, content, format,
and timestamps are not rewritten. Reconnects may replay records, so idempotent
reconciliation is required. A complete historical result still comes from
`getExecutionLogs`/`getTaskRunTrace`; live state is merged with that durable
baseline.

The frontend delivery policy is:

| Measure | Budget / policy |
| --- | --- |
| Store flush cadence | One scheduled animation frame, with a 50 ms timer fallback when frames are unavailable or delayed |
| Records per store application | 256 maximum |
| Pending records | Records are retained and drained in successive bounded batches; there is no synchronous drain-all or automatic overflow refetch |
| Recovery | The durable baseline is refreshed only by the owning trace hook's explicit refetch path; project reset cancels and drops pending work, while reconnect does not synchronously drain it |

The session-log store owns the pending buffer and scheduling. A burst may
therefore take several frames to catch up, but each store application remains
bounded and unrelated execution buckets keep their existing references. There
is no production performance monitor or per-event correlation allocation in
this path.

### Local chat commands

Submit standalone `/clear` in any local chat (Claude, Codex or ACP) to start a
fresh conversation in the same tab. It is handled in the app and never sent to
the provider. The fresh chat has a new identity, no provider resume ID, the same
project, provider, model and permission settings, and the focused composer. It
works in the project's main checkout, or in the review's checkout when the chat
belongs to a review. The old conversation remains in history and can be resumed.
**Clear messages** in the chat menu is different: it erases the transcript of
the chat it is used in.

`/clear` is refused with a message in the transcript while a turn runs, a
question or permission request is open, or a message is queued, including in the
daemon's delivery queue. If the old session cannot be closed, the chat stays in
its tab with that session. If you switch tabs meanwhile, only the tab that was
cleared changes. If you close that tab, no fresh chat opens. Staged comments and
anything typed while the session closes stay with the old chat.
`clearLocalChat` in `src/hooks/useLocalChat.ts` is the shared entry point.

⌘⇧N (Ctrl+Shift+N outside macOS, `START_FRESH_SHORTCUT`) and **Start fresh in
this tab** in ⌘K do the same without typing the command. The keys act on the shown
chat while focus is in it, or nowhere when the chat fills the page. They leave run
tabs, the chat list, a page beside the chat and open dialogs alone, and holding
them acts once. A draft in the composer stays with the old conversation. History
does not list chats that were never sent, so such a chat with a draft or staged
comments is labelled `Draft: …` when it is left, which lists it and keeps it from
being dropped as a duplicate empty chat. Sending its first message removes the
label. ⌥⇧N remains separate: it opens a fresh or empty chat of the selected
project in the tab, and does not end the old session.

In an idle Codex chat, submit standalone `/compact` to compact the current
thread without clearing its transcript. It is unavailable while work or a
question is pending; ordinary sends are blocked during manual compaction.
Compaction completion follows the provider's compaction item and terminal turn,
not just its RPC acknowledgement. A failed compaction releases the live session;
the next prompt can resume its saved thread.

Only exact commands (with optional surrounding whitespace) are recognized.
Arguments, autocomplete and custom prompts are outside this implementation, and
`/compact` in other harnesses is ordinary text; other input retains normal chat
behavior.

### Background activity in local chat

Provider-native background commands are normalized by the adapters into
`background_work` updates and, where the provider has one, `background_roster`
snapshots (`vertebrae_core::session` `background.rs` defines the contract; the
chat store's `stores/backgroundWork.ts` is the only projection). Subagents are not background work: they already appear
with their threads in the threads panel. While a session has background work,
the chat header shows a **Background tasks** toggle with the count of confirmed
running commands. It opens a side panel in the same slot as Files and
Evidence, so opening one closes the others. The panel lists each command's
description, latest provider progress and elapsed time when the provider
reports a start. Terminal outcomes (completed, failed, cancelled, or ended
without a reported outcome) become timeline rows. Background work never keeps
the foreground reply streaming or blocks composition.

The state is runtime-only. Replay never claims work is running now, and a lost
or replaced backend connection marks earlier work *unconfirmed* rather than
finished. No percentage, ETA or heartbeat is synthesized.

Provider coverage: Claude reports `task_started`, `task_updated`,
`task_notification` and `background_tasks_changed` for `local_bash` and
`monitor` tasks; agent tasks are ignored. Codex App Server reports a
backgrounded command as a `commandExecution` item that is still open when the
turn completes; its `item/completed` carries the exit code and usually arrives
between turns, so a Codex session keeps reading notifications while idle.
Codex reports no progress for these commands.

### Claude compaction lifecycle

Claude context compaction is exposed as lifecycle state, not as transcript
content. A `status=compacting` record starts a session-scoped indeterminate
indicator labeled **“Compacting conversation…”**. The UI does not display a
percentage because Claude supplies status boundaries rather than reliable
progress measurements.

The `compact_boundary` event ends the indicator and retains its optional
metadata in the ephemeral session summary: the trigger (`manual` or `auto`)
and the pre-compaction token count. Local chat displays that summary as, for
example, “Conversation compacted (auto) · 4,096 tokens before compaction”.
The next provider usage event supplies the refreshed context-meter value.
Malformed or unrelated system records are ignored, and compact-summary user
records remain excluded from the transcript. Session end, cancellation, and
error paths clear both the active indicator and its completion summary.

## First-Run Installer

On first launch the GUI offers to install Vertebrae's command-line tools so
users can drive workflows from the terminal and run them in the background.
The flow is driven by Tauri commands in `src-tauri/src/install.rs`, which are
thin adapters over the shared [`vertebrae-installer`](../crates/installer)
crate. The GUI is the supported owner of daemon installation, so all installer
UI and lifecycle changes should be made through this flow.

### Machine setup checklist

First launch opens the normal app shell. When this machine is not ready, the
content area shows **Set up this machine**: the `MachineSetupChecklist` in
`src/machineSetup/`. Settings › **This machine** renders the same component.

The only decision is where the backend runs; everything else follows from it.
Rows are listed backend, tools, daemon, agents, skills. Only the first row that
needs the user is open, plus any row that is working or failed; a row whose
prerequisites are missing shows **Waiting**. Each row can still be opened.

- **Backend** defaults to running the backend locally on Docker or Podman
  (`local_backend_runtimes`, `setup_local_backend`, with
  `LocalBackendProgressEvent` stages shown in the row) or connects to an
  existing backend URL and token (`save_sacrum_settings`). Its note says what
  follows: Vertebrae registers this computer with the backend.
- **Tools** lists `vtb`, `vtb-daemon`, `vtb-gate` and `vtb-scorer` from
  `installation_status`. Every tool that is neither installed nor on `PATH` is
  installed as soon as the checklist opens (`install_components`), without a
  click. A failed install is tried once and then waits for **Try again**.
- **Daemon** registers this computer under its computer name, without asking,
  once `vtb-daemon` is installed and the backend is connected.
  `local_daemon_status` runs `vtb-daemon enrollment-status`, which prints the
  enrollment without credentials, and `vtb-daemon registered-name`, which asks
  the backend whether that daemon is the connected account's daemon for this
  location (bounded to two seconds). `register_local_daemon` runs `vtb-daemon
  register`, which reuses the account's daemon for this location or creates one
  (when the name is taken it tries `<name> 2`, `<name> 3` and so on), then
  restarts the service, or installs it to start at login when no launch agent is
  registered. See [Enroll with an account token](SACRUM_CONFIG.md#enroll-with-an-account-token).
  Registration runs once when this computer turns out not to be registered with
  the connected account. After a failure it waits for **Try again**. Settings
  stays open while another account registers this computer. The row is ready when the enrollment points at the
  configured backend URL and the backend confirmed it. An enrollment that the
  backend could not confirm, for example offline, shows **Check again**. It is
  not registered again and does not block the app. A daemon enrolled before
  locations is ready and offers **Link this computer**, unless the backend has no
  locations to bind it to. A registered daemon whose
  service is not loaded is set to start at login (`start_local_daemon_service`)
  once, with **Try again** on failure.
- **Agents** shows whether Claude and Codex are available, from the local chat
  harness catalog, with the reason and how to install and sign in. It never
  blocks setup.
- **Skills and agent context** shows the outcome of the launch-time staging of
  managed skills and agent-context docs (`machine_assets_status`) and can stage
  them again (`provision_machine_assets`).

The machine is ready when Tools (or its probe failed), Backend and Daemon (or
its probe failed) are ready. Agents and skills never block.

Once the checklist has been shown, it stays on screen while later probes run,
so connecting a backend never blanks the page.

There is no way to quit from the checklist; the app stays usable.

### What gets installed

| Component | Purpose | Service registered? |
|-----------|---------|---------------------|
| `vtb` | CLI for managing tasks and workflows | No |
| `vtb-daemon` | Background workflow runner that executes agents | Yes — launchd (macOS) / systemd `--user` (Linux) |
| `vtb-gate` | Claude MCP permission prompt bridge for GUI chat sessions | No |
| `vtb-scorer` | Local code scorer; the only process that loads the scoring model. Clients start it on demand over its socket and it exits when idle | No |

Each binary is copied into a per-OS data dir, set to `0o755`, and symlinked
into `~/.local/bin`. Installing the daemon additionally writes a service
definition and loads it so it starts at login. See
[Install Locations](#install-locations) below.

### Sidecar bundling

`vtb`, `vtb-daemon`, `vtb-gate`, and `vtb-scorer` ship inside the GUI bundle as
Tauri `externalBin` sidecars (declared in `src-tauri/tauri.conf.json`). The supported
packaging entry point is the root wrapper:

```bash
scripts/build-package.sh --release
scripts/build-package.sh --debug
```

From `crates/gui`, the equivalent Bun commands are:

```bash
bun run package
bun run package:debug
```

The wrapper builds and stages the sidecars first, then invokes the Tauri bundle
build. On macOS it defaults to `--bundles app` so the repeatable path produces a
runnable `.app` without requiring DMG tooling; set `TAURI_BUNDLES` or pass
`--bundles` to request another Tauri bundle format. For `--bundles dmg`, the
wrapper first uses Tauri's normal DMG path; if create-dmg fails during Finder
window customization, it retries with Finder customization skipped. Sidecar
staging itself is centralized in `scripts/prepare-sidecars.mjs`,
which runs before Tauri starts Vite or builds the frontend. The Bun launchers
select the local Rust driver for Tauri and its sidecars. Local `tauri:dev`
defaults to debug sidecars. On a cold checkout, you can stage them before
launching Tauri with `SIDECAR_PROFILE=debug bun run tauri:prepare-sidecars`.
Direct npm invocations use the base Tauri configuration and Cargo.

On macOS the wrapper's local bundle build passes Tauri's `--no-sign` option.
This keeps local packaging independent of release signing credentials.

`prepare-sidecars.mjs` (run via `bun run tauri:prepare-sidecars`):

1. Detects the build target triple (honoring `TAURI_ENV_TARGET_TRIPLE`, else
   parsing `rustc -vV`). Supported triples: `aarch64-apple-darwin`,
   `x86_64-apple-darwin`, `aarch64-unknown-linux-gnu`,
   `x86_64-unknown-linux-gnu`.
2. Removes staged sidecars for the other supported target triples so stale
   non-host binaries cannot be bundled accidentally.
3. Runs `forge build --release -p vertebrae-cli -p vertebrae-daemon -p vtb-gate
   -p vertebrae-code-scoring-runtime` with Bun (Cargo is available through the
   fallback), a `fast-release` build (`--profile fast-release`) when
   `SIDECAR_PROFILE=fast-release`, `--fast-release`, or
   `--profile fast-release` is used, or a debug build when
   `SIDECAR_PROFILE=debug`, `--debug`, or `--profile debug` is used.
4. Copies the profile's binaries to
   `src-tauri/binaries/<bin>-<target-triple>` — the naming Tauri's
   `externalBin` expects.

For local builds, it always invokes the configured Rust driver first so changed Rust sources or
environment overrides cannot reuse stale staged binaries. When the build is a
no-op and the staged copies already match the profile, driver, and binary
mtimes (honoring `CARGO_TARGET_DIR`), the copy step is skipped. Switching
between `debug`, `fast-release`, and `release`, or between Forge and Cargo,
forces a restage. Prebuilt CI staging (`SIDECAR_PREBUILT_DIR`) continues to
require the `release` profile so shipping and signing behavior stay unchanged.

At bundle time `tauri-build` copies each staged sidecar next to the GUI
executable, stripping the `-<triple>` suffix. At runtime
`install_components` resolves them relative to the GUI executable using the
target triple baked in at build time, then hands them to
`vertebrae_installer::install_binary`.

Bare Rust builds and tests are intentionally separate from GUI bundling.
`forge build` uses the workspace's default members, which exclude the Tauri GUI
crate. `forge test --workspace --exclude acceptance --exclude gui-acceptance
--exclude daemon-acceptance` still compiles the GUI crate, but `build.rs`
removes `externalBin` from Tauri's build configuration unless
`VERTEBRAE_BUNDLE_SIDECARS=1` is set by the Tauri packaging scripts.

### When the checklist is shown

`MachineGuard` in `src/machineSetup/FirstRun.tsx` wraps every page. The pure
rules live in `machineReadiness` (`src/machineSetup/machineChecklist.ts`): the
machine is ready when every required tool is installed at the symlink path we
manage or resolvable on `$PATH`, and the shared config has a backend URL and
API token. Agents, skills, the optional scorer, and a managed binary's
`needs_refresh` flag never bring the checklist back. Stale managed binaries are
refreshed silently, but
[never while a daemon runs](update-recovery.md#when-the-app-starts). A failed tools probe does not block an already-working
install.

Once the machine is ready, `ProjectGuard` keeps the URL on the page and shows a
prompt in place when no project is selected: **Add your first project** when
none exist, otherwise **Pick a project** (⌘O).

### Adding a project

`useProjectForm` and `ProjectFields` are one form shown in two places. While
there are no projects, the page itself is the form (`FirstProjectForm`), and
⌘O and ⌘K lead there through `useStartAddProject`. Once a project exists, every
**Add project** action opens `AddProjectPanel` in the entity side panel.

The form suggests a **ticket prefix** from the name, which Sacrum uses to number
tickets (`ON-1`, `ON-2`). If the backend already has the project, its prefix is
shown read-only; if it has none, the field starts empty because setting one
numbers every ticket the project already has.

`ProjectPanel` shows a saved project and sets its prefix. It opens from the
details button on a ⌘O row or **Project details** in ⌘K. The prefix can change
until the project has tickets. Setting it on a project that already has tickets
asks for confirmation, because Sacrum numbers them at once and then locks it.

The `check_project_name` command reports whether the folder and name can be
added; `initialize_project` applies the same rule, so the panel and the command
cannot disagree. A folder that is already added reopens its existing project.
Adding a project writes to the shared config and the backend, never to the
project folder.

Launch a dev build with `VITE_FORCE_WELCOME=1` to show the checklist even on a
ready machine; **Continue** releases it once the required rows are ready.

### Fresh local backend setup

Fresh Docker and Podman installations resolve the latest published backend
from the `backend-master/latest.json` release manifest before provisioning.
The resolved image digest and release metadata are saved with the installation.
If the manifest cannot be fetched or validated, setup reports the error rather
than using a bundled older image. Reopening an existing installation uses its
saved image; backend updates remain available through Settings.

### Updates in the GUI

The GUI neither looks for releases nor installs them. The
[daemon does both](update-recovery.md#updates-by-the-daemon), and the GUI shows
what it says, like `vtb upgrade` does. `hooks/useAppUpdate.ts` asks for the
status every 15 seconds, and every second while an update is unfinished.

Settings > Updates offers **Install update**, the only click an update needs.
The app stays open while files and the daemon are replaced. When the daemon then
reports `open_app`, `useRestartForUpdate` saves open tabs and unsent drafts and
quits the app, which
[the daemon opens again](update-recovery.md#restarting-the-app). When something
cannot be saved, the app stays open, says why and tries again. An available
release, a failed update and a delayed restart each add one notification. An
available release also adds a badge in the sidebar.

Images of the local backend are not part of a release. The GUI checks for them
at the start and every 15 minutes (`localBackendUpdate.ts`).

### Install Locations

| Item | macOS | Linux |
|------|-------|-------|
| Data dir (shared root) | `~/Library/Application Support/Vertebrae` | `~/.local/share/vertebrae` |
| Staged binaries | `<data dir>/bin` | `<data dir>/bin` |
| Installed skills root | `~/Library/Application Support/Vertebrae/skills` | `~/.local/share/vertebrae/skills` |
| GUI app state | `<data dir>/app-state.json` | `<data dir>/app-state.json` |
| User symlinks | `~/.local/bin` | `~/.local/bin` |
| Daemon service file | `~/Library/LaunchAgents/com.vertebrae.daemon.plist` | `~/.config/systemd/user/vertebrae-daemon.service` |
| Service manager / id | launchd label `com.vertebrae.daemon` | systemd `--user` unit `vertebrae-daemon` |
| Daemon logs | `~/Library/Logs/vertebrae/{daemon.log,daemon.error.log}` | `~/.local/state/vertebrae/logs/{daemon.log,daemon.error.log}` |

`app-state.json` holds GUI-local view state (currently the last opened
project). The project registry is in the daemon's `local-chat.db`; see
[Project registry](architecture.md#project-registry). All client data dirs are derived from
`vertebrae_installer::data_dir()`.

Vertebrae-installed skills use the provider-neutral
`vertebrae_installer::installed_skills_dir()` contract. Each bundle is stored
as `<installed skills root>/<name>/SKILL.md`. The installer owns idempotent
creation of the root through `provision_installed_skills_dir()` and preserves
existing contents; the skills-assets layer owns files below it. The GUI stages
this bundle in its application setup hook before provider capability discovery,
independently of project registration. Provider integrations append this
absolute root to their normal discovery and must not create `.claude`,
`.agents`, or `.codex` directories or change the active project to expose it.
On Linux this is application data under `.local/share`, not configuration under
`.config`.

The Tauri setup hook resolves Claude's executable, PATH, and installed-skill
compatibility once and shares that immutable result with local-chat sessions.
Installing or updating Claude Code or managed skills while the GUI remains
open takes effect after restarting the application; the cached warning and
fallback guidance are still delivered to each affected session.

### Uninstalling

There is no GUI uninstall flow. Undo an install from the terminal:

1. **Remove the daemon service manually:**

   ```bash
   launchctl bootout gui/$UID ~/Library/LaunchAgents/com.vertebrae.daemon.plist
   rm -f ~/Library/LaunchAgents/com.vertebrae.daemon.plist
   ```

   On Linux, use `systemctl --user disable --now vertebrae-daemon` and remove
   `~/.config/systemd/user/vertebrae-daemon.service`. This does **not** remove
   the staged binaries or the `~/.local/bin` symlinks.

2. **Remove the symlinks and staged binaries manually:**

   ```bash
   # symlinks
   rm -f ~/.local/bin/vtb ~/.local/bin/vtb-daemon ~/.local/bin/vtb-gate \
     ~/.local/bin/vtb-scorer

   # staged binaries (macOS)
   rm -rf "~/Library/Application Support/Vertebrae/bin"
   # staged binaries (Linux)
   rm -rf ~/.local/share/vertebrae/bin
   ```

   Removing the binaries and symlinks is enough to bring back the machine
   setup checklist on next launch, provided none of `vtb`, `vtb-daemon`, or
   `vtb-gate` is otherwise resolvable on `$PATH`.

## Real-Time Sync

The GUI maintains a WebSocket connection to Sacrum via Phoenix channels:

- Connects to `ws://host:port/socket/websocket?token=api_token`
- Joins the authenticated `accounts:me` channel once per connection for daemon and project events. Project selection leaves this subscription in place.
- 30-second heartbeat, exponential backoff reconnection (100ms -> 30s)
- Receives broadcasts for task/workflow/execution changes from all clients and
  daemon CDC updates and ephemeral `daemon_metrics` telemetry from the account
  channel
- Emits Tauri events including `TaskChangedEvent`, `WorkflowChangedEvent`,
  `StepExecutionChangedEvent`, `NotificationChangedEvent`,
  `DaemonChangedEvent`, and `DaemonMetricsEvent`

Sacrum mirrors regular project events onto `accounts:me`, carrying the owning
`project_id` on every account copy. The GUI consumes chat catalog and review
thread creates, updates and deletes from the joined account channel across
projects. A physical review thread delete can carry the last live row: the
event name determines removal. Project projections include the connection identity
and owning project ID. Retained query partitions use this scope across project
switches. Inactive query data can be garbage-collected. An explicit scoped read
restores it on demand. Chat inference and durable execution live independently
of these caches. Switching between projects on the same connection preserves
active chats, including queued turns, and their original project paths.
Daemon lifecycle and metrics are account scoped.

At Sacrum revision `cbcc54a67da4314c283dc227aa407eeca976208f`, the producer's
`ProjectChannelCdcContract` lists 46 regular events. The GUI websocket
dispatcher covers them as follows:

| Project events | GUI consumer |
|---|---|
| Task create/update/delete | Task lists, details, hierarchy and pipeline counts |
| Workflow and step create/update/delete, step transition create/update/delete, workflow transition create/delete | Workflow topology and pipeline views |
| Task run create/update, run step change, task step change | Run controls, movement and pipeline views |
| Step execution create/status change, session log create/update | Execution history and logs |
| Section create/update/delete | Task sections and checklists |
| Artifact and artifact link create/update/delete | Artifact lists, associations and presentations |
| Notification create/update/delete | Durable activity |
| Chat catalog and review thread create/update/delete | Native chat catalog and review thread projections |
| Task parent change, dependency create/delete, code reference create/update/delete | The companion task update carries the new parent. Dependency and code-reference changes refresh the owning retained task detail. |

The daemon fleet performs one account-scoped snapshot on initial load and after
reconnect recovery. Sacrum's GraphQL fleet/detail response is authoritative for
the durable identity and the current live snapshot. Between snapshots,
`DaemonChangedEvent` replaces durable projections and `DaemonMetricsEvent`
merges only live fields into already initialized fleet/detail projections; a
metrics event never creates a phantom daemon. Metrics are ephemeral, so a
missed event is recovered by the next fleet/detail query rather than a periodic
list poller.

Which projects are enabled at which daemon's location is the exception. Sacrum
announces neither those changes nor checkout reports, so `useProjectLocations`
reads them again every 15 seconds while the Daemons page is open. The daemon
inspector groups projects into those found at the location, those the owner blocked,
and those without a checkout. All rows share one list, so a row keeps its focus when
a change moves it to another group. `useSetProjectLocation` gives each project its
own mutation: the row changes only once Sacrum has confirmed it, and an error stays
on that row. The button sends the value it names, never the opposite of what Sacrum
has. The states are derived in one place, `Standing` in
`crates/sacrum-client/src/project_locations.rs`; see
[Locations](vtb-guide/locations.md#in-the-gui). Sacrum does not project free
resources, so the inspector shows the age of the last report instead of amounts.

Below its name and state, a project with a reported commit shows how that commit stands
against the integration branch, with the age of the report and of the fetch.
`useRevisionFreshness` asks the local daemon for it in a query of its own, so the
buttons and states never wait for a remote, and `describeFreshness` in
`daemons/revisionFreshness.ts` words it. An unknown comparison names its cause and
is never shown as up to date.

Where tasks may run is read the same way by `useTaskPlacements`. The task detail
shows it under the properties, with Sacrum's reasons when a task cannot start and the
age of the reports they rest on. It opens `AssignLocationsDialog`, which changes
any number of tasks at once. `usePlaceTasks` succeeds with one outcome per task:
saved tasks are deselected, and the others stay selected with their reason.

The same read says why an active run [cannot start yet](vtb-guide/locations.md#when-a-run-cannot-start).
`RunWaitDetails` shows it for the task, and `TaskChildren` counts and names the
waits of its children with `runWait.ts`. Live run events carry no reason, so
`useTaskRunChangeListener` reads the placements of the changed task again. When that
fails, the last answer stays, and `StaleNotice` says how old it is.

What a project or ticket requires of a machine is edited in `RequirementsDialog`,
opened from `ProjectPanel` and `TaskPlacementControl`. It edits a `RequirementsDraft`
and always shows `useRequirementsPreview` of it before **Save** is offered. The daemon
compares the draft with what is saved and with the machines' reports, in
`crates/sacrum-client/src/task_placement/preview.rs`, which `vtb requirements` uses
too. The GUI only words the result. A failed save keeps the draft.

### Activity notifications

The Activity panel (`NotificationsPanel`) shows two kinds of notification from
`notificationStore`:

- Ephemeral application notices: available GUI and local backend updates
  (`update.ts`) and a chat whose provider session may not have closed
  (`ChatWindowManager`). They live only in the session, survive project
  switches, and their read and dismiss state is local. Realtime change
  listeners update caches only; they don't add Activity entries.
- Durable project notifications that execute scripts publish through Sacrum
  (`vtb::notifications::send`). `useNotificationChangeListener` keeps them in
  the store: when the project scope starts it pages through every unread
  notification (`listProjectNotifications`, 200 per page); on each WebSocket
  `connected` it pages from the newest held notification rewound 5 seconds;
  and it applies `NotificationChangedEvent` creates, reads and deletes. Both
  paths merge by Sacrum ID. Results and events from an earlier project scope
  are dropped, and `resetProjectScopedStores` clears durable notifications.

Durable messages are Markdown rendered with `MarkdownContent`, so `vtb://task`,
`ticket`, `epic` and `artifact` links open their surfaces; an artifact link
opens the Artifacts page with `?artifactId=` and selects it once listed.
Unsupported `vtb://` types render as plain text. Read state lives in Sacrum:
"Mark read", "Mark all read" and following a link call
`markNotificationsRead` in batches of 200, and the item shows read once Sacrum
returns it or a `notification_updated` event arrives; a failed call leaves it
unread. Dismissing is local to the session and project: a dismissed durable
notification stays hidden when history repeats it. The store keeps the newest
50 of each kind, so a large unread backlog shows its newest 50.

### Live diagrams in Markdown

`MarkdownContent` registers both sandboxed SVG renderers and native React
component renderers. A completed `statechart` fence mounts `StatechartPreview`
with the same XState v5 JSON subset and controls as a statechart artifact.
Unfinished fences remain code, and invalid machines show an inline diagnostic.
Viewer interaction survives additional text streaming after the closed fence.

In conversations associated with a ticket, **Save as artifact** promotes a valid
fence to an artifact attached to that ticket with
rendered statechart metadata, preserves its original body, and replaces the
fence preview with the saved artifact link and embed. Save failures remain
visible with a retry action; pending saves cannot populate a later project's
cache. Conversations without a ticket association, including those associated
with a task or epic, show the preview without the save button. This action does
not edit the chat transcript or create a project attachment.

A completed `flow` fence plays its JSON or YAML flow spec with `FlowPlayer`, or
lists the compiler errors with their spec paths. `useFlowSpec` and
`FlowSpecView` (`components/shared/`) hold the shared parse, compile and
render-or-errors body, which forwards `onActivatePart` for drill-down.
`ChatDiagramBlock` carries the ticket-scoped **Save as artifact** rules above
for both fence kinds; a saved flow is a `flow`/`json` or `flow`/`yaml`
artifact (detected the same way as the parser: a body starting with `{` is
JSON) with rendered presentation. Flow artifacts play in the artifact preview
and inline wherever a chat message links them with `vtb://artifact`.

The flow player's left **Story** panel follows the current beat by default.
During playback, references use compact filename rows and the active part is
marked when a step association is available. Pausing restores evidence details.
**Browse story** exposes the full navigator without interrupting playback;
**Resume following** returns to the current beat. Opening a reference pauses
playback and switches to browsing, keeping the evidence stable for reading.
The full navigator groups whole-flow evidence, then each
beat's evidence and acting parts, rails and cards. Actor disclosures show their
evidence counts; a selected part or followed card appears in the inspector at
the panel foot. Playback expands and scrolls to the current beat until the
reader scrolls the list; **Jump to current** restores following. `S` toggles the
panel, `N` / `Shift+N` open the next/previous source reference and seek to its
beat, and Up/Down/Enter navigate the panel. Fitting reserves the panel's left
space beside the zoom gutter; collapsing returns that space to the diagram.

## Data Flow

```
CLI mutation -> Sacrum GraphQL API -> Sacrum broadcasts on WebSocket
            -> GUI WebSocket receives -> Tauri event -> React hooks -> Refetch & re-render

GUI mutation -> Tauri command -> GraphqlClient -> Sacrum GraphQL API
            -> Sacrum broadcasts on WebSocket -> React hooks -> Update state

Daemon mutation -> Sacrum GraphQL API -> `accounts:me` CDC broadcast
              -> GUI WebSocket -> `DaemonChangedEvent` -> daemon cache projections

Enrolled daemon -> `daemon:<id>` report/heartbeat -> Sacrum live registry
                -> `accounts:me` `daemon_metrics` -> `DaemonMetricsEvent`
                -> live fields merged into initialized daemon projections
```

### Decision model settings

Settings → Decision Model saves one optional machine-wide provider/model role
through the shared settings editor, including revision checks and discard/reload
behavior. It reuses provider profiles and discovered model catalogs; provider
selection determines the harness and credentials. The role is disabled by
default and independent of chat defaults. Stale enabled selections are reported
without preventing settings from loading; disabling retains the selection. See
`SACRUM_CONFIG.md` for resolution semantics and follow-up integration boundaries.

### Dictation model download

`/settings/parakeet` shows the Parakeet speech model, its license and its
installation. Settings → Chat → Dictation and the command palette's **Set up
dictation** open it. Code that needs the model on first use calls
`openParakeetPage` in `src/parakeetRoute.ts`. An open chat stays beside the
page with its draft.

`crates/sacrum-realtime/src/parakeet_model/` owns the rules:

- `release.rs` pins the model revision, its files and the exact license text.
  Changing the revision or the license digest asks every user again.
- `consent.rs` keeps the decision in
  `<data dir>/models/parakeet/license-acceptance.json`. A missing, corrupt or
  outdated record is no acceptance. Only its check makes a `DownloadGrant`.
- `ParakeetInstaller` is the installer's interface. `install` takes a
  `DownloadGrant`, so nothing is fetched before the decision is read again.
  It reports progress, stops on cancel and leaves nothing partial active.
- `installer.rs` is the installer the app uses. It downloads into
  `staging/<revision>` beside the decision, checks every file there and renames
  the folder to `revisions/<revision>`. Nothing else activates a model. An older
  revision is removed only after that. A failed download keeps its bytes for the
  next try, a cancelled one does not. `installed_directory` gives the verified
  files to code that runs the model, without a network.

The page saves an acceptance only when the user ticks the agreement and
presses **Download model**.

## Local chat associations

See [Local chat associations](chat-associations.md) for the inference flow,
header disclosure, persistence and prototype limits.

## Local chat attention states

Each chat has one attention state. It is derived in `utils/chatAttention.ts`
and drawn by `ChatAttentionDot` on the pane header, the history rows and the
launcher. In priority order:

| State | Signal | Dot |
|---|---|---|
| blocked, shown as "Needs an answer" | pending permission, plan or question in the current root turn; gate drafting/rejected while idle | accent + reason, such as "Allow Bash?" |
| error | lifecycle `error` | err, no glow |
| needs-you | turn-end check answered yes for an unviewed completed turn | accent + "Asked you something" |
| your-turn | the check answered no, is pending, or failed | muted |
| running | the agent is working | ok with the running glow (glow only means running) |
| closed | session closed | hollow |
| idle | none of the above | none |

The turn-end check (`classify_chat_turn_attention`) makes at most one
decision-model call per live completed root turn. It is never run for child
threads, discussions, cancelled or failed turns, turns with a deterministic
signal, or queued follow-ups. Each answer is stored as a chat catalog
classification keyed by turn identity and settings fingerprint. Replayed
history only looks the answer up and never asks the model. A failure or a
disabled model shows your-turn. Viewing the turn in the focused window clears
your-turn and needs-you; the user's reply clears them too. Viewed markers are
saved in localStorage. The launcher glows only while a chat is running and
shows a flat dot when chats are blocked, errored or need you ("N need
you"). `chatAttentionJumpOrder` puts blocked chats first, then the oldest.

## Rail destinations

`utils/appDestinations.ts` is the one list behind the rail, its tooltips, the
shortcuts and the command palette:

| Destination | Shortcut |
|---|---|
| Attention | ⌘1 |
| Tasks | ⌘2 |
| Artifacts | ⌘3 |
| Workflows (the Atlas page) | ⌘4 |
| Conversations (the chat) | ⌘5 |
| Reviews | ⌘6 |
| Daemons | none |
| Settings | ⌘, |

The app opens on Attention: `/` redirects to `/attention` in `src/router.tsx`.

## Task attention states

Every task has a one-line summary, defined in `utils/taskSummary.ts`. The
Attention page, Tasks rows, board cards and the task detail header all draw it
with `TaskSummaryLine`, so the words are the same everywhere:

`[state: reason · waited] · [workflow › step · blocked · run · children done]`

Tasks use the chat attention states and `chatAttentionRank`; there is no second
order. `summarizeTask` takes the most urgent signal from the task's run and its
associated chats. Equal states put the longest wait first.

| State | Task signal | Action |
|---|---|---|
| blocked, shown as "Needs an answer" | an associated chat has a pending permission, plan or question | Open chat |
| error | the newest run failed and the task is open, or an associated chat errored | Open run, or Open chat |
| needs-you | the run waits at a `human_input` step (the reason is its question), or a chat's turn-end check answered yes | Answer, or Open chat |
| your-turn | an associated chat finished its turn | Review changes (the branch's review) if the chat has its own branch, else Open chat |
| running | the run is queued, executing, stopping or waiting on child tasks, or a chat is working | none |
| idle | none of the above | none |

- "Blocked" in task text only means dependencies ("blocked by other tasks"). It is
  not an attention state.
- A chat that only waits on a gate adds nothing, because the run already
  reports that gate with its question.
- Step names are labels. State and colour come from the run status,
  `step_type`, `completed_at` and chat attention.
- A waiting chat that belongs to no task in the project has no row. The page
  shows **1 chat without a task needs you** in the view bar instead.
- Actions open existing surfaces. They never move a task or start a run.

**Where it is computed.** The GUI computes the summary. Permission prompts and
turn-end answers exist only in the local chat, so Sacrum could not rank them,
and every other input is already in the query cache that realtime events keep
current. `useTaskSummaries` gathers the inputs. Active runs come with the task
list. `useLatestTaskRuns` finds failed runs in the open-task run history and
checks each against that task's own newest run, so a later run replaces an old
failure. When that history cannot be loaded the page says so and does not claim
that nothing needs the user.

The Attention page keeps its order while the pointer or focus is in the list
(`useHeldSections`) and offers **Show N changes** instead of moving rows.
Elapsed times share one minute clock (`useMinuteClock`).

## Reviews

`pages/review` is a review's page (`/reviews/:reviewId`, `reviewRoutes.ts`). It
reads a branch without a chat, and is the only place that shows a branch's
changes. `useHunkWalk`, `ChangesQueue`, `HunkWalk` and `AllChangesView` take
steps, a place and marks, and do not know where those come from. The daemon
saves the marks (`useReviewMarks`).

- **From the keyboard.** ⌘K offers **New review** on every page, also in the
  focused area's own scope (`everywhere` on a `PaletteItem`). It opens
  `/reviews/new` in the branch search. ↓ goes from the search to the first
  branch, ↑ on the first branch goes back, and ↵ opens the branch in focus.
- **From a chat.** **Open review** in the chat's header and the command palette,
  and a click on its pull request, open the review of the chat's branch
  (`useChatReview`). A branch without a review gets one. A chat
  without a branch of its own offers none. A chat of another project switches to
  that project first, as the page shows only the selected project's reviews.
- **Two tabs.** A review opens on the Explainer (`Explainer.tsx`): the story's
  summary, What to check, one diagram at a time, and the chapters at the right
  edge, or above the diagram when the page is 960px or narrower. At the edge, a
  long list scrolls on its own to the marked chapter. The other tab is the code.
- **Without a story** (`Untold.tsx`) the summary is what the pull request says,
  else the ticket, else the commit messages, and names its source
  (`useReviewIntent`). The size by area and the commits follow (`Outline`, read
  with the revision's changes), then What to check. What there is none of is
  left out.
- **A story is written only when asked.** Creating or opening a review starts
  none. **Write story** is on the Explainer. ⌘K has what applies of Write,
  Update and Rewrite story, and Stop writing (`storyActions.ts`). Rewriting asks
  first. When a story lands, it replaces the summary. For a reader who has
  scrolled, the size and commits stay until they leave the Explainer, and
  `HeldPlace` keeps the section they read where it is on the screen. If the
  story is too short to scroll by, space above makes up for it until it is out
  of view.
- **Diagrams and chapters move together** (`diagrams.ts`). The chapter of the
  beat on screen is marked. A chapter opens its first chunk not reviewed yet.
  Coming back from code opens the first diagram and beat that show the chapter
  read last, else the first diagram. A part opens the code it stands for. A
  spec that does not compile is left out.
- **Keys:** ⌥↑/⌥↓ by chunk, with ⇧ by file, and v to mark. ↑/↓ move the line
  cursor, Page Up/Down and Space move it by a page. The diff takes focus when
  it is drawn, and again when a discussion, comment or finding on it closes, so
  none of them needs a click first.
- **The line cursor** (`lineCursor.ts`) is on a line whenever the code is shown,
  except on a file without lines. It opens on the chunk's first changed line and
  goes on through every chunk and file, past folded files and those without
  lines. The current chunk is the one the cursor is in, and moving by chunk or
  from the file list takes the cursor along. ⇧ extends the lines, c asks about
  them at once, o opens the discussion on the line and Esc makes the lines
  picked one again. Collapsed lines are a stop where ↵ expands them. With the
  mouse: select lines and press the gutter's button.
- **Discussions belong to the review.** `ReviewDiscussions` gives the diff the
  same contexts a chat's `SelectionDiscussionProvider` does, without a main
  chat: `DiscussionActions.attach` is absent, so nothing offers to send there.
  The daemon keeps the discussions and says where their lines are on the
  current revision; `discussionPlaces.ts` draws them. One whose code is gone
  stays in the list under the changed files and opens above the diff.
  Its `ChatSession` has the discussion's ID and a `ReviewDiscussionBinding`,
  which keeps it out of the chat lists, and out of the session index that syncs.
  Closing the page lets an answer finish (`discussionSessions.ts`).
- **Editing from a discussion.** Next to Ask, **Edit code** (⌘⇧↵) sends the text
  as a request to change the files. While it waits for another edit or a chat,
  the discussion says so. Its diff is then shown under the transcript
  (`DiscussionEdits.tsx`), marked Uncommitted, with **Undo edit**. A refused
  undo gives its reason there, and a failed or stopped edit names the files it
  left changed. Only the last edit is open; earlier ones are folded. An edit
  that changes the discussed lines moves its discussion above the diff, and the
  focus goes with it (`focusLeft`). The page has no commit or pull request
  controls.
- **Findings** come placed on the current revision, and change on screen with it
  (`useReviewPlace`). An open one is a card on its line (`FindingCard`, drawn
  through `AllChangesView`'s `notes`), if the diff shows that line. All are in
  What to check: the open ones between the pull request's comments and what
  nobody verified, the closed ones folded. Both places dismiss, with a reason,
  and reopen (`useFindingStatus`). **Fix** starts an edit in a discussion of
  its own and opens it, so `ReviewDiscussions` wraps both tabs.
- **A merged branch** (`ReviewRecord.merged`) shows its changes as they were
  merged. The branch bar says into what and when, in place of what the branch
  and its remote do not share; only commits still on the remote are shown there.
  Once the branch is deleted, the page does not offer to check it out, nor say
  that a story needs it checked out. When the merged commits cannot be found, it
  says "Changes not found".
- **When the branch moves,** `branch_review_changed` reads the review again. The
  shown revision stays until the next is cut and parsed, then they are swapped
  in one step. `reviewPlace.ts` keeps the reader and the line cursor on the same
  chunk and line. If the chunk is gone, they go to what its file has in the same
  gap, else to the next chunk. A first story that arrives while the code is read
  leaves the reader in file order on their line.
- **File order:** the file list, the walk and the diff go through the files in
  the same order. The diff names files it cannot draw (binary, too large, mode
  only) above the others, so `loadRevision` puts them first (`diffOrder.ts`).
- A revision never changes, so its changes are cached by revision ID and
  nothing invalidates them.
- **The bar under the title** (`BranchBar`, on both tabs) shows the pull request,
  its checks, open comments and how the branch stands against its remote.
  `useReviewRemote` gathers it. The standing is reread every 10 seconds, GitHub
  every 5 minutes, or every 30 seconds after a push it does not show yet. A
  merged pull request's branch has no standing (`standingToShow`). Each
  part says on its own what is missing: no pull request, not signed in, or no
  answer. None of them holds up the diff.
- **The checks' timeline** (`CiTimeline`, **Timeline** in the opened checks)
  draws a bar per job on one axis for all the pull request's workflow runs.
  `useCiRuns` reads each run (`get_github_ci_run`): again when its checks change,
  and every 30 seconds until it ends. `ciBars.ts` is the pure part: spans, ticks
  and the words for a bar. Skipped jobs, jobs a rerun kept and checks without
  times are named under their workflow, not drawn. A run that cannot be read is
  drawn from the checks' own times. The bars are one tab stop; ↑, ↓, Home and
  End move over them.
- **Comments** (`useWorktreeReview`) are on their lines, with
  reply and resolve, and all in the Review list (`r`; `[` and `]` step), also
  those whose line is gone.
- **Rows of the branch lists** (`TargetRow`) go to one place from anywhere on
  them. Its link or button covers the row under what the row says, so the focus
  fills all of it and tooltips keep working; a press on a column is passed on
  to it. Controls of their own in a row, such as `TicketKey`, keep their press.
- **The ticket's key** is beside the title in Reviews and in a review's header,
  and opens the ticket (`useReviewTickets`). Which ticket is the daemon's to
  say. Without one, or when Sacrum does not answer, nothing takes its place.
- **The branch lists** read pull requests and standings in one call per project
  (`useBranchRemotes`), after the rows are shown. A pull request's state is in
  words. One once read stays, with its checks, while GitHub cannot be reached.
- **Refresh** (`useRefreshReviews`), in Reviews, in a review's bar and in ⌘K on
  both, reads again what is on screen from GitHub and fetches every remote. No
  local branch and no file changes. One runs at a time per project, also when
  started from different places. It waits for a read already under way and then
  reads again, so the answer is never older than the press. It does not wait for
  a failed read's own retries. "Last read" is when GitHub last answered, on
  demand or not (`readAt` in `useBranchPrs`).

## Files section filesystem refresh

A chat's Files section (`WorktreeFiles`) shows its checkout: a tree whose
changed files are marked, and the files open for reading and editing. The marks
compare the working tree, including untracked files, with the branch's
merge-base (`useFileStatuses`).

The mounted section owns a Rust `notify` watch of its worktree. Native
notifications are batched in fixed 150 ms windows and reload the marks and the
loaded folders. `.git` internals and access-only events are
filtered before queueing; Git's `check-ignore` filters ignored paths, retaining
tracked files and ignore negations. Queue overflow, OS rescan requests and
filtering failures conservatively invalidate the lists. Watch startup failure
is visible in the section, and **Refresh files** stays in the command palette.

The subscription is released on worktree changes, unmount and native
window destruction. Each mounted section has its own subscription identity, so
notifications cannot refresh a different worktree. Open documents retain
their snapshot-at-read contents and drafts.

The worktree-delta recorder uses the same native filesystem subscription
implementation, owned by its runtime rather than the Files section. A 25 ms
batch window coalesces file events before refreshing an idle checkpoint;
there is no periodic idle Git polling. Tool boundaries take priority over
filesystem signals, and an idle snapshot is discarded if a tool start was
queued while it was read. Tool completion still takes bounded settling
snapshots to capture late writes. Watch registration failure disables recording
with a warning instead of falling back to polling or using stale baselines.
The recorder releases its subscription on shutdown or worktree replacement.

File links in replies open current files, not recorded ones. See
[Chat file references](chat-file-references.md) for how a link finds its checkout.

## Chat side column and code comments

The Files icon in the conversation header toggles the chat's side column
(Files · Discussions · Background tasks), a resizable panel beside the
mounted conversation. The main composer draft and conversation scroll survive
opening and closing it. The splitter can use the available window width without
a fixed pixel or percentage cap, keeping only a 180px usable minimum for each
surface. Closing the panel retains the existing unsaved-document
Save/Discard/Cancel gate.

The side column always sits beside the transcript; it never replaces it.
Showing any section while the chat panel is compact expands the panel to the
full (maximized) view, and switching sections keeps it expanded. Closing the
side column, or Escape outside a control that handles Escape itself, returns
to the compact chat. A chat the user expanded stays expanded when the column
closes, and collapsing the panel while a section is shown closes the column.
Below a 1100px chat width only source evidence (file references) replaces the
transcript as the chat's view, keeping the composer.
**⌘⇧B** closes the column, or opens the section shown last. Without one it opens
Files, and in a chat without a checkout, a section that has something to show.
**⌃⌘1–3** show Files, Discussions and Background tasks. None of them reads Git.

Click, drag and shift-click select code passively in inline tool-call diffs and
in open files. Focus the code and use Up/Down (Shift to extend) for keyboard
selection. Press the gutter **+** to open a comment dialog
anchored beneath the selected lines. The selected
range remains highlighted while composing, including after focus moves into the
input; submitting either action clears it. Cancelling keeps the selection.
The dialog offers **Discuss inline**, and on a tool-call diff also
**Send to main chat**. Discuss inline submits the question
to a read-only thread rendered at that code anchor; questions, answers and
follow-ups stay together in the code.

Each thread's conversation is a hidden chat-store session (`discussion: true`)
driven by the local chat lifecycle: the global event router streams its events,
and the thread renders the session with the main chat's `ChatTranscript`, so
prose, tool calls and results, and errors look as they do in the main
conversation. Discussion sessions are never persisted, summarized into history,
reused by chat openers, titled or used for chat association. Clicking the
discussion body or its file/range label highlights the
original source range; the close icon collapses the discussion to its marker.
The follow-up composer has a separated action row using the same compact button
styles as the initial comment dialog. Reopening a discussion restores its source
selection. Selection highlighting excludes the annotation and composer rows.

Send to main chat attaches the original snapshot and dialog text to the main
composer without sending. Selection and
opening the dialog send no model request. The next explicit main send includes
the attachment and the user's composer draft.

Mini conversations are in memory for the mounted session/worktree. They survive
panel close/reopen, but switching that identity or restarting the application
retires them and closes their sessions. Each thread owns one harness
session: the first question starts it with the anchor (path, side, line range,
selected snapshot, outdated flag) as JSON context, and follow-ups are new turns
in that session carrying only the question, plus a one-time note once the
anchor becomes outdated. The discussion context is part of the session's
developer instructions, after the main chat's instructions and agent-context
index. Cancel marks the turn stopping and interrupts it without closing
the process; the turn settles when the provider reports it interrupted.
Only the active thread keeps an idle session; a collapsed thread's session
closes once its reply settles, and its next question resumes the provider
conversation by its resume id (or restarts it with the anchor when the
provider never reported one). Changing the discussion harness or provider
starts a fresh session from the anchor; transcripts are never replayed.

Discussion sessions launch like the main chat for the same worktree: the same
tools, MCP servers, skills, hooks and setting sources, differing only in their
developer instructions (`discussion` on `CreateLocalChatSessionInput`). They
use the parent chat's permission mode, read when the session starts and on
every turn, so a mode change in the main chat applies to the discussion's next
turn (normalized to what the discussion's harness supports). Approval requests
reach the discussion thread through the shared permission bridge with the main
chat's controls. A discussion records tool changes into the parent chat's
association worktree, so its edits appear in the branch's review like any other. The
discussion and the main chat may edit the same worktree at once; nothing locks
it. Requests can still be attached to the main composer. One thread is
active at a time; collapsed diff markers reopen prior discussions. Changed
patches mark anchors outdated without replacing their original code snapshots,
except where the discussion's own edit changed its lines: then
`follow_discussion_edit` re-captures the anchor from that edit's recorded
post-image, over the selected lines widened to every line the edit changed
within or across them (`LineMap::follow`), so the thread stays on the code it
changed. It runs when the discussion's `worktree_delta` annotation arrives and
once per anchor when a mapping reports it outdated; an edit by anyone else
still makes the anchor outdated, and a rebase clears the outdated note.
Away from the diff, an opened anchored discussion in the Discussions section
shows its diff chunk (`spanChunk`: the span's hunk rows plus up to three rows
of context, as a one-hunk patch from `chunkPatch`). The chunk is drawn by a
lazily loaded Pierre `PatchDiff` with the review page's diff options and the
discussed lines selected. Listed rows stay one line each, and a detached
discussion shows its original selection instead. A discussion started on a
branch's diff, before that diff left the chat, is listed as detached too. It
can still be read, asked and sent.

Diff surfaces subscribe to stable discussion actions and anchor locations;
streamed message state updates only the thread UI. Screen readers receive a
terminal status announcement rather than every streamed chunk. Discussion errors
show readable recovery messages; diagnostics retain the request ID and error
category without logging selected code or provider payloads.

A comment on lines of a tool-call diff is a pending comment in `ChatWindow` (the
`kind: "diff"` variant of `PendingComment`), sent with the next message by
`formatTextCommentsForReply` and cleared on send. Comments are in-memory only.

- `thread/toolChange/diffLineMapper.ts` is the pure line arithmetic: it parses
  patches into hunks and finds the rows of a span. `diffComments.ts` places each
  comment on the patch of its tool call.
- `DiffReviewContext` carries comments and placements from `ChatWindow` to the
  tool calls; `hooks/useDiffComments.tsx` builds each surface's Pierre
  annotations and gutter handler (separate from `usePierreDiffOptions`, which
  is appearance only). Annotations share one slot per side and line. Inline
  diffs mount near the viewport, so their comments appear once the diff mounts.
- CodeView only republishes an item when its `version` changes, so
  `AllChangesView` bumps the version when annotations or the diff change.

### GitHub review threads on the review page

When the branch has a pull request, its review page shows the PR's review
threads, and the viewer can reply, resolve and reopen them (see
[Posting to GitHub threads](#posting-to-github-threads)). GitHub reads and
local placement are kept apart:

- `get_github_pr_review_threads` reads the threads of the PR the caller
  names through `crates/github`, at most 10 pages of 50 threads and 30
  comments per thread, and reports truncation. The backend caches answers
  for 20 seconds (64 PRs, keyed by host, repository and PR) and shares a read
  already in flight; `refresh` bypasses the cache.
- `stores/prSync.ts` owns the threads, like the rest of a branch's PR state
  (`stores/prReviewThreadsSync.ts` does the reads): they live in the branch's `worktreePrStore` entry (`reviewThreads`) and
  reset whenever its link changes. A shown branch's threads are read with
  each fresh read of its PR, so they share the poller's cadence, its pause
  while the window is hidden, its backoff and GitHub's rate-limit hold-off.
  They are re-read past the cache when a PR read's
  head differs from the threads' (`headOid`): after a push lands, GitHub's
  new anchors are read rather than the cached ones. One read per branch is in
  flight at a time, an answer a later read replaced is dropped, and a failed
  read keeps the threads already shown. `useWorktreePr` exposes them and the
  open (unresolved) count.
- `stores/reviewThreadNotices.ts` records a PR's thread IDs on its first read;
  a later read that finds threads not seen before adds one `info`
  notification to the Activity panel.
- `map_worktree_pr_review_threads` places each published anchor on the shown
  comparison through `src-tauri/src/review_anchors/`, the one line mapper
  (Vertebrae discussions use it too). It reruns when the shown revision changes,
  so a branch that moves takes its threads along without another GitHub read. A thread is placed:
  - on its unchanged lines (a range for multi-line comments), possibly moved
    by later edits;
  - edited, which keeps the published line and published code. The card
    names the published lines the edit changed (`editedLines`, from the same
    line map) and marks them in the published snippet; an edit that only
    inserted lines inside a range is named as such;
  - outdated, with the original code;
  - unverified, when the PR head isn't fetched locally;
  - unplaceable, when the anchor is invalid or the file can't be read;
  - at file level, or not shown in this comparison.
- `workspace/githubReview/` holds the page's side: `model.ts` (placement to
  markers, outdated groups and the rail's files), `useGithubPlacement.ts`,
  `useReviewController.ts`, `useWorktreeReview.ts`, `markers.ts`,
  `diffAnnotations.tsx` (the `AllChangesView` adapter), `GithubThreadCard.tsx`
  and `ReviewRail.tsx`.
- `markers.ts` draws one neutral avatar marker per side and line into
  Pierre's rows. A file with markers gives every drawn line a lane on the
  right (`markers.shadow.css`), so markers never cover code. The lane is
  pinned by its right edge (sticky), so it does not shift when Pierre starts
  measuring the code column (as it does once a card is open). Threads that
  share a line share one marker. The marker has no text nodes: its initials,
  count and drift glyph come from CSS. Activating it expands its threads in
  the line's annotation slot. Resolved threads fold to their first line
  until shown.
- Each file header has an **Outdated n** pill that lists that file's outdated
  threads in the first diff row's annotation slot, beside any line threads
  there.
- The Review rail lists every thread grouped by file in line order. It opens
  from the bar's thread count or `r` outside text fields; on a narrow page it
  folds the file list or overlays the
  diff. Choosing an entry shows its thread in the diff (an overlaying rail
  closes so it does not cover the thread). A thread the diff can't show
  expands in the rail instead.
- Focus returns to what opened a card (a marker, an Outdated pill, a rail
  entry) and, when the rail closes, to the bar control that opened it.
  Targets are logical and resolved inside the page's pane, so Pierre's
  recycled rows and a second pane never take the focus.
- ⌥↑/⌥↓ stop at marker lines. `o` on a line without a Vertebrae discussion
  toggles its GitHub threads.
- `[` and `]` (matched by physical key) step to the previous and next thread
  in the rail's order (`stepThread` in `model.ts`), from the focused card or
  rail entry, else from the line cursor, else from the last thread stepped
  to. The card stepped from closes; the next one opens where it can be read
  (the diff, else the rail, which opens) with focus in it. Stepping stops at
  either end. Esc closes a focused card.
- **Open on GitHub** is a neutral icon (GitHub glyph and external arrow) in
  the card's header.
- Open threads and the rail survive a change of revision.

#### Discussions linked to GitHub threads

Private discussions and GitHub threads are peers on a line. A discussion is
always drawn at its own anchor, and the threads on the same lines are drawn
beside it, never around it. They are joined by typed links on the discussion
(`SelectionThread.links`, saved as the review thread's `links`):

- `context`: the discussion reads the thread. Every turn carries it: the
  first turn's `githubThreads` (resolution, outdated state, comments, from the
  PR state `useWorktreePr` holds), and each follow-up's `GitHub threads now`.
- `posted`: the discussion posted the thread (`start`) or a reply to it
  (`commentId`). A posted new thread is read as context too.

`put_review_thread` takes `add_links` (validated GitHub node IDs, merged
once each) and `remove_link`. Neither moves the discussion. Every path that
stores links (capturing an anchor, a new anchor, `add_links`) applies the
same rules: node IDs only, a comment only on a `posted` link, each link
once, at most 100 per discussion (Sacrum's limit). `origin_ref`
holds only a full-file discussion's identity.

Discussions gain these links from what they post, and from the threads included
when they start:

- `capture_review_anchor` takes a typed `subject`: a selection (its text is
  checked against the captured lines) or a GitHub thread (the lines are read
  as is). A GitHub subject needs worktree content and a GitHub node ID
  (`vertebrae_github::is_valid_node_id`), and adds the `context` link.
- A discussion shows one chip per linked GitHub thread under its header.
  **Reads thread by @x** has a
  dismiss that removes the `context` link; without it the chip reads
  **Thread by @x**. What the discussion posted there is a suffix
  (**· started here**, **· replied here**), so provenance stays visible
  while the discussion reads the thread.
- Discussions lists every discussion where it is drawn, by line. A row says
  how many GitHub threads it reads.
- A new line discussion offers **Include thread by @x** chips for the
  line-placed GitHub threads on its path and side that overlap the
  selection (`includeThreads.ts`). Included threads become `context` links of
  the new discussion.
- Esc and close only close the discussion view. The discussion and any unsent question (kept by the controller)
  stay.
- **Send to main chat** in a chat's discussion that reads threads attaches one
  `github_thread` pending comment for
  each thread it reads (`github-thread-<thread>-<discussion>`), each with
  its questions and replies. It sends nothing, and the discussion's draft
  stays. Sending the same pair again replaces its attachment. The message is
  formatted like a diff comment, so the sent turn reads back into a code
  card. Its chip reopens the discussion.

#### Posting to GitHub threads

A card offers **Reply on GitHub**, **Resolve** and **Reopen** only where the
thread read says the viewer may (`viewerCanReply`, `viewerCanResolve`,
`viewerCanUnresolve`); without permission they are hidden. A private line
discussion offers **Comment on GitHub** once its lines are on the PR. Every
public action is neutral with the GitHub glyph; the accent stays on private
actions.

- `crates/github` sends each write as one GraphQL mutation
  (`write_review_thread`, a `ReviewThreadWrite`), through the client's
  authentication and error mapping. A GraphQL `FORBIDDEN` or an HTTP 403 is
  `forbidden`, and a request timeout is `timeout`. A mutation GitHub took
  without errors but whose answer does not show the written node is
  `Unconfirmed`, which reaches the GUI as `timeout`: it may be on the PR, so
  it is checked before it is sent again. These reach the GUI as
  `GithubErrorKind`s. The thread read also returns `viewerLogin`.
- `write_github_pr_review_thread` sends the write once and then drops the
  PR's cached thread read. A read already in flight still answers its
  callers, but its answer is not cached. `prSync.writeWorktreeReviewThread`
  refuses a write when the branch now links a PR other than the one the user
  saw. After any outcome it re-reads the threads past the cache and drops
  reads that started before the write.
- `githubReview/threadWrites.ts` keeps the drafts per chat: one slot per
  GitHub thread (`thread:<id>`, its reply and resolve state), per line
  discussion and PR (`comment:<scope>:<id>`), per discussion's reply to a
  thread it reads (`discussion-reply:<scope>:<discussion>:<thread>`, so two
  discussions of one thread reply apart). They are separate from the unsent private
  questions of `SelectionDiscussions`, so closing a card and Esc
  keep both. `GithubWritesContext` (provided by `ChatWindow` and the review
  page) binds the store to the linked PR.
- The composer names the PR, the lines and the audience before posting. A
  click posts, and so does ⌘↵ (the hint, a live status, names the post it
  sends). **Discard** offers **Undo**, which takes the focus. **Reply on
  GitHub** in a discussion that reads a thread (**Reply to @x** when it reads
  several) seeds the reply from the latest answer and opens its composer
  inside the discussion, wherever it is open, whether or not the thread's
  card is. It never posts, and **Send to main chat** only attaches private
  context.
- A failed post keeps the draft. A 403 offers no Retry, only "<Action> on
  GitHub". Other failures keep Retry. A timeout's retry first re-reads the
  thread. The write counts as posted when a matching node (the viewer's
  comment with that body, the resolved state, a new thread by the viewer on
  those lines) appears beyond what matched before. When the threads cannot
  settle it (unknown viewer, truncated comments), the user is sent to GitHub
  instead. **Reply and resolve** posts the reply and then resolves. If the
  resolve fails, the reply is kept and only the resolve is offered again;
  when a timed-out reply is found posted, its resolve is sent then. A send
  that throws counts as a timeout.
- **Comment on GitHub** maps the discussion's retained lines onto the PR head
  (its base for removed lines) with `map_review_threads`. It is unavailable
  until they are there unchanged. A posted comment starts a thread,
  published at once as a one-comment review rather than left in the
  viewer's pending review (where only they see it and it cannot be
  resolved). Its tooltip tells lines that differ from the PR (push them)
  from a check that could not run because the PR's commits are not fetched
  (`usePlaceOnPr`: `unpublished` and `unavailable`). A failed post leaves
  the discussion on its lines.
- Once GitHub has a discussion's post (as it answered, or as a timeout's
  check found it), the port's `posted` hook saves its links (`posted`, plus
  `context` for a new thread) through `put_review_thread`. The discussion
  stays on its lines. A failed save is the slot's `unlinked` post: the
  composer shows **Link discussion**, which saves the links again through the
  PR that took the post and never writes to GitHub. It shows whatever the
  lines now check as against the PR (a new head, say), and Forget keeps it.
  A reply's link takes its comment from GitHub's answer
  (`write_github_pr_review_thread` returns the thread and, for a reply, the
  comment). Only a reply whose answer was lost is matched in the threads
  read after it; one they cannot show (unknown viewer, truncated comments)
  is not linked, since a `posted` link without a comment would say the
  discussion started the thread. Every
  write and save goes through the port of the PR it was started on, so a
  post that lands after a switch to another PR leaves that PR's drafts and
  links alone.

### Tool activity disclosure

The shared Thread renderer groups consecutive normalized tool calls with
syntax-derived activity summaries and lazy raw disclosure. See
[Tool activity summaries](tool-activity-summaries.md) for supported syntax,
evidence limits, local evaluation and the compiled benchmark fixture.

### Panel source viewers and editors

Artifact JSON and workflow source/configuration panels use the lazy shared
`PanelCode` surface. See [Panel code surfaces](panel-code-surfaces.md) for its
draft/reset contract, language policy, migrated inventory and ranked follow-up
candidates.

### Review thread catalog IPC

`putReviewThread` accepts a complete typed anchor and position. Use the same
thread UUID for updates. `tombstoneReviewThread` is idempotent for a known
tombstone and reports an error for an unknown thread. Updates to a known
tombstone fail locally. `listReviewThreads` reads the account-scoped cache for
a configured project. The standard chat history excludes discussion sessions.

Subscribe to `reviewThreadChanged` for durable changes to visible threads. The
event identifies the project and thread and carries the current thread or
`null` when it is removed. Local writes, remote writes, and the removal of
queued descendants use the same event. Use `reviewThreadCatalogRecovered` to
reload the complete project projection after startup or reconnect, including
an empty snapshot. A failed CDC merge emits `reviewThreadCatalogRecoveryNeeded`;
the global catalog listener requests recovery for the current account.

Git capture stages the anchor ref before acquiring the catalog lock so file
reads and hashing cannot delay catalog writes. If the process stops after
creating the ref but before saving its repository entry, the ref can remain
in Git without a catalog record. Catalog recovery releases only tracked
refs. An orphan in this window retains its blob until the ref is removed.

### Headless Daemon Client & Desktop-Quit Continuity

The desktop GUI connects to `vtb-daemon` over the local Unix domain socket
(`DaemonChatRuntimeClient` in `crates/gui/src-tauri/src/local_chat/uds_bridge.rs`)
instead of owning an embedded `LocalChatSessionManager` writer.

- **Quit continuity:** Quitting the desktop app mid-turn with a queued follow-up
  leaves the conversation actor running in `vtb-daemon` in its original worktree.
  The queue drains once, file changes and transcript deltas persist to SQLite WAL
  (`local-chat.db`), and reopening the GUI restores gap-free history and live
  `(epoch, seq)` events.
- **Version-locked updates:** On `Hello` mismatch, `DaemonConnectionBanner`
  prompts the user to restart/update the matching `vtb-daemon` rather than
  opening a second writer.
- **Retired frontend write paths:** Legacy frontend ACP transcript file writes
  (`saveAcpTranscript` / `writeAcpTranscript` / `persistAcpTranscript`) are
  removed; `crates/chat-runtime` persists ACP transcripts incrementally in
  `local-chat.db`.
- **Operational runbook:** See [Headless Runtime & Dual-Peer Daemon](architecture.md#headless-runtime--dual-peer-daemon-crateschat-runtime-cratesdaemon)
  for dual-peer lifecycle, SQLite WAL backup/rollback, version-locked upgrade
  order, and troubleshooting.
