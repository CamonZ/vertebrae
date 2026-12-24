import { useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import {
  commands,
  type ProjectScope,
  type RunLogEntry,
  type RunLogPage,
  type SessionLogCreatedEvent,
  type SessionLog,
  type StepExecution,
  type TaskRun,
} from "../bindings";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";
import { errorMessage, unwrapCommand } from "../query/commandResult";
import { mergeRunLogPages, projectRunLogs } from "../query/runLogPages";
import { listenUntilDisposed, sameProjectScope } from "../stores/projectSelection";
import { useRetainedEventListener } from "./useRetainedEventListener";

interface History {
  run: TaskRun | null;
  gate: StepExecution | null;
  rows: RunLogEntry[];
  live: ReadonlyMap<string, SessionLog>;
  contexts: ReadonlyMap<string, StepExecution>;
  cursor: string | null;
  busy: boolean;
  failure: string | null;
}

const initial: History = {
  run: null,
  gate: null,
  rows: [],
  live: new Map(),
  contexts: new Map(),
  cursor: null,
  busy: true,
  failure: null,
};

function verifyRun(
  run: TaskRun,
  runId: string,
  taskId: string,
  scope: ProjectScope | null
) {
  if (
    run.id !== runId ||
    run.task_id !== taskId ||
    (scope && run.project_id !== scope.project_id)
  )
    throw new Error("Run scope mismatch");
}

function nextCursor(page: RunLogPage, seen: Set<string | null>) {
  if (!page.has_more) return null;
  if (!page.next_cursor || seen.has(page.next_cursor))
    throw new Error("Invalid run history cursor");
  seen.add(page.next_cursor);
  return page.next_cursor;
}

async function fetchWindow(
  taskId: string,
  runId: string,
  scope: ProjectScope | null,
  cursor: string | null,
  loaded: ReadonlySet<string>,
  signal: AbortSignal
) {
  const fetched = new Map<string, RunLogEntry>();
  let run: TaskRun | null = null;
  let before = cursor;
  let overlap = false;
  const seen = new Set([cursor]);
  // Bridge multi-page reconnects before publishing the new suffix.
  do {
    const page = await unwrapCommand(
      commands.getRunLogPage(runId, before, scope)
    );
    signal.throwIfAborted();
    verifyRun(page.task_run, runId, taskId, scope);
    run ??= page.task_run;
    for (const entry of page.entries) {
      const id = entry.session_log.id;
      fetched.set(id, entry);
      if (loaded.has(id)) overlap = true;
    }
    before = nextCursor(page, seen);
  } while (loaded.size && before && !overlap);
  return { run, fetched: [...fetched.values()].reverse(), before };
}

// A reconnect supersedes pre-request snapshots, but never a write
// received while the page was in flight.
function reconcileLive(
  current: History["live"],
  atStart: History["live"],
  fetched: RunLogEntry[]
) {
  const live = new Map(current);
  for (const { session_log } of fetched) {
    const id = session_log.id;
    if (live.get(id) === atStart.get(id)) live.delete(id);
  }
  return live;
}

async function waitingGate(
  run: TaskRun,
  gate: StepExecution | null,
  scope: ProjectScope | null
) {
  if (run.status !== "waiting" || !run.latest_step_execution_id) return null;
  if (gate?.id === run.latest_step_execution_id) return gate;
  return unwrapCommand(
    commands.getExecution(run.latest_step_execution_id, scope)
  );
}

// The pane remounts on run/scope changes. One reader serializes paging and
// recovery so a tail refresh can never advance the backward cursor.
export function useRunLogHistory(
  taskId: string,
  runId: string,
  scope: ProjectScope | null
) {
  const [history, setHistory] = useState(initial);
  const reader = useRef<{
    older: () => void;
    retry: () => void;
    refresh: () => void;
    execution: (execution: StepExecution | null) => void;
    live: (event: SessionLogCreatedEvent) => void;
  } | null>(null);

  useRetainedEventListener("sessionLogCreatedEvent", (event) =>
    reader.current?.live(event)
  );
  useRetainedEventListener("sessionLogUpdatedEvent", (event) =>
    reader.current?.live(event)
  );
  useRetainedEventListener("taskRunChangedEvent", (event) => {
    if (event.task_run_id === runId && sameProjectScope(scope, event.scope))
      reader.current?.refresh();
  });
  useRetainedEventListener("stepExecutionChangedEvent", (event) => {
    if (event.task_run_id === runId && sameProjectScope(scope, event.scope))
      reader.current?.execution(event.execution);
  });

  useEffect(() => {
    let current = initial;
    const controller = new AbortController();
    const { signal } = controller;
    let reading = false;
    let pending = false;
    let failedOlder = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const publish = (changes: Partial<History>) => {
      current = { ...current, ...changes };
      setHistory(current);
    };
    const refresh = () => {
      if (timer !== undefined || signal.aborted) return;
      timer = setTimeout(() => {
        timer = undefined;
        if (reading) pending = true;
        else void read(false);
      }, 250);
    };

    async function load(older: boolean, snapshot: RunLogEntry[]) {
      const liveAtStart = current.live;
      const loaded = new Set(older ? [] : snapshot.map((row) => row.session_log.id));
      const { run, fetched, before } = await fetchWindow(
        taskId,
        runId,
        scope,
        older ? current.cursor : null,
        loaded,
        signal
      );
      const gate = older
        ? current.gate
        : await waitingGate(run, current.gate, scope);
      const live = older
        ? current.live
        : reconcileLive(current.live, liveAtStart, fetched);
      return {
        live,
        rows: mergeRunLogPages(current.rows, fetched, older),
        gate,
        run: older ? current.run : run,
        cursor: loaded.size ? current.cursor : before,
        busy: false,
      };
    }

    function updateTab(run: TaskRun | null) {
      if (!run) return;
      queryClient.setQueryData(queryKeys.runSnapshot(scope, runId), run);
    }

    async function read(older: boolean) {
      if (reading || signal.aborted || (older && !current.cursor)) return;
      reading = true;
      const snapshot = current.rows;
      publish({ busy: true, failure: null });
      try {
        const next = await load(older, snapshot);
        signal.throwIfAborted();
        publish(next);
        if (!older) updateTab(next.run);
      } catch (error) {
        failedOlder = older;
        if (!controller.signal.aborted)
          publish({ busy: false, failure: errorMessage(error) });
      } finally {
        reading = false;
        if (pending) {
          pending = false;
          refresh();
        }
      }
    }

    reader.current = {
      older: () => {
        void read(true);
      },
      retry: () => {
        void read(failedOlder);
      },
      refresh,
      execution(execution) {
        if (execution?.id) {
          publish({
            contexts: new Map(current.contexts).set(execution.id, execution),
          });
        }
        refresh();
      },
      live(event) {
        if (!sameProjectScope(scope, event.scope)) return;
        const id = event.step_execution_id;
        const known =
          current.contexts.has(id) ||
          current.rows.some((row) => row.step_execution.id === id);
        if (
          current.run &&
          !known &&
          current.run.latest_step_execution_id !== id
        )
          return;
        const log = event.session_log;
        if (log)
          publish({ live: new Map(current.live).set(event.log_id, log) });
        if (!log || !known) refresh();
      },
    };
    const dispose = listenUntilDisposed<string>(
      { listen: (callback) => listen<string>("websocket-state-changed", callback) },
      ({ payload }) => {
        if (payload === "connected") refresh();
      }
    );
    // A discarded StrictMode mount must not issue a second IPC request.
    queueMicrotask(() => {
      void read(false);
    });
    return () => {
      controller.abort();
      reader.current = null;
      clearTimeout(timer);
      dispose();
    };
  }, [taskId, runId, scope]);

  const projection = useMemo(
    () => projectRunLogs(history.rows, history.live, history.contexts),
    [history.rows, history.live, history.contexts]
  );
  return {
    ...projection,
    run: history.run,
    oldestLogId: history.rows.at(0)?.session_log.id,
    gate: history.gate,
    busy: history.busy,
    failure: history.failure,
    hasMore: !!history.cursor,
    older: () => reader.current?.older(),
    retry: () => reader.current?.retry(),
  };
}
