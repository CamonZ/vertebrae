import { act, renderHook, waitFor } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { commands, type RunLogPage, type SessionLogCreatedEvent, type TaskRun } from "../bindings";
import { createMockStepExecution, createMockTaskRun } from "../test/test-utils";
import { useRunLogHistory } from "./useRunLogHistory";

const events = vi.hoisted(() => ({ created: vi.fn<(event: SessionLogCreatedEvent) => void>() }));
vi.mock("./useRetainedEventListener", () => ({
  useRetainedEventListener(name: string, handler: typeof events.created) {
    if (name === "sessionLogCreatedEvent") events.created = handler;
  },
}));

const scope = { project_id: "project-1", connection_id: "account" };
const time = "2026-01-01T00:00:00Z";
const run = createMockTaskRun({ id: "run", latest_step_execution_id: "step" });
const step = createMockStepExecution({ id: "step", task_run_id: "run", started_at: time });

/** What Sacrum serves, newest log first; nothing here depends on a checkout. */
function page(task_run: TaskRun, ids: string[]): { status: "ok"; data: RunLogPage } {
  const entries = ids.map((id) => ({
    step_execution: step,
    session_log: {
      id, step_execution_id: "step", content: id, format: "harness", oversized: false, content_bytes: 1,
      inserted_at: time, updated_at: time, logical_key: null, item_started_at: null,
    },
  }));
  return { status: "ok", data: { task_run, entries, next_cursor: null, has_more: false } };
}

function deliver(id: string, from = scope) {
  events.created({
    scope: from, log_id: id, step_execution_id: "step",
    session_log: { id, content: id, step_execution_id: "step", created_at: time },
  });
}

const open = () => renderHook(() => useRunLogHistory("task-1", "run", scope));
const logs = (history: { current: ReturnType<typeof useRunLogHistory> }) =>
  Object.values(history.current.logsByExecutionId).flat().map((log) => log.id).sort();

it("recovers a run that finished elsewhere while the pane was closed", async () => {
  const finished: TaskRun = { ...run, status: "completed", actual_daemon_id: "remote-daemon" };
  vi.spyOn(commands, "getRunLogPage")
    .mockResolvedValueOnce(page(run, ["2", "1"]))
    .mockResolvedValue(page(finished, ["4", "3", "2", "1"]));

  const first = open();
  await waitFor(() => { expect(first.result.current.busy).toBe(false); });
  act(() => { deliver("3"); });
  expect(logs(first.result)).toEqual(["1", "2", "3"]);
  first.unmount();

  const { result: reopened } = open();
  await waitFor(() => { expect(reopened.current.run?.status).toBe("completed"); });
  act(() => {
    deliver("4");
    deliver("5", { ...scope, connection_id: "another-account" });
  });

  expect(logs(reopened)).toEqual(["1", "2", "3", "4"]);
  expect(reopened.current.run?.actual_daemon_id).toBe("remote-daemon");
});
