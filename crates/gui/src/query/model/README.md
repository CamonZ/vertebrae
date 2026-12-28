# Project cache ordering

Two models describe how cached project data stays current while replies, realtime events, project switches and reconnects interleave. From the repository root:

```sh
scripts/check-project-cache-tla.sh
cd crates/gui && bun run test src/query/projectCache.model.test.ts src/hooks/pipelineCount.model.test.ts
```

The script needs Node with npm, and Python 3. It checks both models, eight negative controls and every trace in [traces](traces) with everystate. The tests run the production queries, listeners, scope store and reconnect handler, with only daemon commands and events replaced. They fail if production stops matching a committed trace, so the traces the script checks are the ones production produces. Run them with `-u` to record an intended change, then run the script.

## ProjectCache

One row with the same ID in projects a and b, at versions 1 to 3, with one replacement of the account connection. Three surfaces follow it: the task list, the task detail and a task's runs. On the list, version 3 is the task's deletion. `Seeds` is TRUE for detail and runs, where an event can create the entry before its first read returns.

| Action | Production |
| --- | --- |
| Select | `selectProjectScope` with the same connection, then the project's view opens |
| Replace | `selectProjectScope` with a new connection, which drops every project's data |
| Mutate, Serve | The server commits a change, or answers a read from what it has committed |
| Deliver | `useTaskChangeListener` or `useTaskRunChangeListener` applies the event |
| Reply | `taskListOptions` replays events onto the answer. `mergeFetchedTaskRuns` keeps changed rows. `readTaskDetail` takes an answer nothing overtook. |
| Reread | `readTaskDetail` asks again when an event overtook the answer |
| Disconnect, Reconnect | Undelivered events are lost, then `recoverAccountConnection` renews reads |
| Late | The answer to a read that was replaced arrives |

`Isolated`: a row only appears under the project it came from. `Fresh`: a row never falls behind a version already shown or delivered. `Converged`: once nothing is in flight, loaded rows match the server.

## PipelineCount

One step count and two created tasks. Events add to the count and carry no total, so `readListSnapshot` rereads a summary that an event overlapped, up to three times.

## Ordering assumptions and bounds

- Events for one project arrive in commit order. Any event may be lost when the socket drops, and none is lost without a drop.
- An answer reflects every change committed before the read was sent.
- `useAccountReconnect` renews pending reads after any disconnected status. The status reads as disconnected until the socket first reports, so reads pending at launch are sent again.
- A runs reply overtaken by an event keeps the event's row even if the answer is newer. The newer change has its own event, or a reconnect rereads it.
- A detail read overtaken three times in a row merges the last answer by `updated_at`. The schedules stop at two changes per project, so they do not reach that merge.
- A pipeline summary overlapped on all three reads is accepted as it is and can stay wrong. `Changes=3` shows this.
- An event for a change that a pipeline summary already includes must arrive before that summary. `Ordered` states this. Production does not enforce it: when the event comes later, the task is counted twice until the next reread. The summary has no revision to compare, so closing the gap needs a server change.
- Reads that fail, unopened views, filtered lists, rendering and the socket itself are outside the models. A finite trace cannot show that a read eventually completes.

## Counterexamples

The script requires these traces to be rejected. The first three were recorded from production before the fixes made with these models. The same schedules now pass as `reconnect-during-first-read` and `overtaken-read`.

| Trace | What went wrong |
| --- | --- |
| list- and runs-reconnect-during-first-read | A reconnect joined a first read sent before the outage and kept its stale answer |
| detail-overtaken-read | A stale task answer replaced the newer version an event had delivered |
| pipeline-event-after-summary | The double count described above, which production still does |
