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
