import { act, render } from "@testing-library/react";
import { vi } from "vitest";
import type { SessionLog, SessionLogCreatedEvent } from "../bindings";
import { Thread } from "../components/thread/Thread";
import { runToThreads } from "../components/thread/normalize";
import { useSessionLogChangeListener } from "../hooks/useSessionLogChangeListener";
import {useScopedSessionLogs} from "../hooks/useScopedSessionLogs";
import type { ExecutionLogBucket } from "../query/sessionLogs";
import {
  createMockStepExecution,
  createMockTaskRun,
  testProjectScope,
} from "./test-utils";

/**
 * Rendered live execution trace for replay tests. Test files mock
 * `../bindings` so `sessionLogCreatedEvent.listen` is a spy and pass it to
 * `renderTrace` to deliver events through the production listener.
 */
export type Receive = (event: { payload: SessionLogCreatedEvent }) => void;

export const execution = "exec-live";

export function executionLogs({
  logsByExecutionId,
}: {
  logsByExecutionId: Partial<Record<string, ExecutionLogBucket>>;
}) {
  return logsByExecutionId[execution]?.logs;
}

const startedAt = "2026-03-17T10:00:00Z";
const taskRun = createMockTaskRun({ id: "run", started_at: startedAt });
const step = createMockStepExecution({
  id: execution,
  task_run_id: taskRun.id,
  started_at: startedAt,
  step_type: "llm_inference",
});

export function project(logs: SessionLog[]) {
  const thread = runToThreads({
    taskRun,
    stepExecutions: [step],
    logsByExecutionId: { [execution]: logs },
  }).at(0);
  if (!thread) throw new Error("Missing execution thread");
  return thread;
}

export function Trace() {
  useSessionLogChangeListener();
  const logs = executionLogs({logsByExecutionId:useScopedSessionLogs([execution])});
  return <Thread thread={project(logs ?? [])} />;
}

export const snapshot = (
  sequence: number,
  type: string,
  data: Record<string, unknown>,
  stream = "root"
): SessionLog => ({
  id: `row-${String(sequence)}`,
  step_execution_id: execution,
  format: "harness",
  logical_key: `harness:event-${String(sequence)}`,
  created_at: `2026-03-17T10:00:0${String(sequence)}Z`,
  content: JSON.stringify({
    version: 1,
    event_id: `event-${String(sequence)}`,
    stream_id: stream,
    sequence,
    semantics: "snapshot",
    type,
    data: type === "text" ? data : { tool_call_id: "search", ...data },
  }),
});

export function renderTrace(listen: { mock: { calls: [Receive][] } }) {
  vi.useFakeTimers();
  render(<Trace />);
  const receive = listen.mock.calls.at(0)?.[0];
  if (!receive) throw new Error("Missing session log listener");

  return async (log: SessionLog) => {
    receive({
      payload: {
        scope: testProjectScope,
        log_id: log.id ?? "",
        step_execution_id: execution,
        session_log: log,
      },
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(50);
    });
  };
}
