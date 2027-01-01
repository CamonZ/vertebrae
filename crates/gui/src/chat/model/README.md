# Chat history window

From this directory run `npx --yes everystate HistoryWindow.tla`. The checked configuration uses 42 pages, four resident history pages, 32 cached reverse cursors and three revisions. Page 1 is the newest page. The model stores pages newest first and the implementation stores them oldest first.

| Action | Implementation |
| --- | --- |
| Request | `moveWindow` in [sessionHistory.ts](../../query/sessionHistory.ts) claims the current replay object. |
| Older and Newer | [shiftWindow](../historyWindow.ts) moves one page. [adjacentRange](../../query/historyRange.ts) recovers missing cursors. |
| Commit and Fail | `moveWindow` publishes a projection or retains the last committed range. |
| Reset | `jumpToLatest` or replacement of the active session invalidates pending work. |
| Late | `ownsRequest` rejects a response that has lost ownership. |

Set Guard to FALSE in a copy of the configuration to reproduce a Fresh violation after Request, Reset and Late. The model assumes a stable ordered sequence of pages per revision and successful recovery of a missing cursor. It checks bounds, contiguity and stale installation. Parser semantics, storage, rendering, retries eventually succeeding and the separate live tail are outside its scope.

Checked against the uncommitted changes based on `9f8dae35`. The [store oracle](../historyWindow.test.ts) exercises eviction, reloading and cancellation against real store operations.

# Gate chats, streamed text and run navigation

`scripts/check-gui-chat-tla.sh` checks four models, their negative controls and traces recorded from the production store, hooks and event bridge. It needs `bun install` in `crates/gui`. The same tests run in the normal GUI suite, where they assert the invariants on fixed and generated schedules.

| Model | Bounds | Invariants | Guard removed, invariant violated |
| --- | --- | --- | --- |
| [GateResolve](GateResolve.tla) | 2 concurrent Resolve calls, 3 chats, 3 backends | One chat holds the gate, every pending Resolve starts that chat, a closed chat stays closed, a chat shows only its own backends | `JoinPending`, ResolveReusesChat. `FenceEvents`, ClosedStaysClosed |
| [GateSync](GateSync.tla) | 3 run stages, 4 reads | Once the reads for every change finish, the chat shows where the run is | `LatestWins`, SettlesOnRun |
| [StreamFinal](StreamFinal.tla) | 2 items, 2 chunks each | One message per item, and one final text per finished item once history has loaded | `KeepFirstFinal`, OneMessagePerItem |
| [RunNavigation](RunNavigation.tla) | 2 runs of 4 visits, one without logs, 3 log pages each, 3 places to go back to | The pane shows the run and visit chosen last and each Back shows the one before. Once nothing loads, the reader is at the chosen visit or where they were | `Replace`, Landed. `Exact`, Selected |

| Action | Implementation |
| --- | --- |
| Resolve, Open | `resolveGateInChat` in [useGateChat.ts](../../hooks/useGateChat.ts) reads the draft, then opens, joins or replaces the gate's chat. |
| Start, StartFailed | `kickoffGateSession` starts the agent once the daemon is ready, or records the error. |
| Text, Close, Reopen | [localChatEventBridge.ts](../../hooks/localChatEventBridge.ts), `markSessionClosed` or a session error, and `doStartSession` |
| Read, Show, Fail | `syncGateChatsForRun` in [useGateChatSync.ts](../../hooks/useGateChatSync.ts) |
| Go, Back | `goToRunPlace` and `goBackInRunPane` through [runNavigation.ts](../runNavigation.ts), from the controls of the run pane and [RunSteps.tsx](../../components/ChatWindow/run/RunSteps.tsx) |
| Page, Scroll, Reconnect | [useRunScroll.ts](../../components/ChatWindow/run/useRunScroll.ts) answers scroll requests as `useRunLogHistory` loads pages |
| Delta, Finish, LateDelta, LateFinal | `appendMessage` for a local chat, and `parseSessionLogs` through `useRunLogHistory` for a run pane |
| Reopen, Answer, Install, Fail, Retry | [sessionHistory.ts](../../query/sessionHistory.ts) for a local chat, and `useRunLogHistory` for a run pane |

The conformance tests are [gateResolve](../../hooks/gateResolve.conformance.test.ts), [gateSync](../../hooks/gateSync.conformance.test.ts), [streamFinal](../streamFinal.conformance.test.tsx) and [runNavigation](../../components/ChatWindow/run/runNavigation.conformance.test.tsx). The traces in [violations](violations) were recorded with one production guard removed. The check fails if any of them conforms.

Differences and assumptions:

- GateResolve covers a gate with saved answers. Its chat is replaced after its session ends. A gate without a draft resumes in place, which `useGateChat.test.ts` covers. The model gives every launch its own backend. Production builds that ID from the chat ID and the current millisecond, so the test clock advances at each step.
- GateSync allows an earlier status to return briefly if the daemon answers two overlapping reads out of order. The change itself starts a later read, which settles it. A failed read is repaired only by the next change. Evaluation turns that wait for a busy chat are not modelled.
- StreamFinal assumes that a final text is stored when it is sent, that chunks arrive in order, and that repeats keep their item ID. Text without an item ID, message order, turn endings and rendering are outside it.
- A run pane shows nothing until its first page names the executions, so its traces omit the shown text until then.
- RunNavigation places each visit's logs on one page. It knows a position only as the tail, a visit's heading or a message in it. The conformance test also compares exact offsets, in a simulated layout. Focus, live output while reading and failed pages are outside it.
- The daemon, Sacrum and the webview are outside all four models.
