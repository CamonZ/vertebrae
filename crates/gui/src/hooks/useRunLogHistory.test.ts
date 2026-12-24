import { StrictMode } from "react";
import { deferred } from "../test/digDeeperFixture";
import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  commands,
  type RunLogPage,
  type SessionLogCreatedEvent,
} from "../bindings";
import { createMockStepExecution, createMockTaskRun } from "../test/test-utils";
import { queryClient, queryKeys } from "../query";
import { runToThreads } from "../components/thread/normalize";
import { useRunLogHistory } from "./useRunLogHistory";

const events = vi.hoisted(() => ({
  connected: vi.fn<(event: { payload: string }) => void>(),
  created: vi.fn<(event: SessionLogCreatedEvent) => void>(),
}));
vi.mock("./useRetainedEventListener", () => ({
  useRetainedEventListener(name: string, handler: typeof events.created) {
    if (name === "sessionLogCreatedEvent") events.created = handler;
  },
}));
vi.mock("@tauri-apps/api/event", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/event")>()),
  listen: (_: string, callback: typeof events.connected) => {
    events.connected = callback;
    return Promise.resolve(vi.fn());
  },
}));

const scope = { project_id: "project-1", connection_id: "local" };
const time = "2026-01-01T00:00:00Z";
const run = createMockTaskRun({ id: "run", latest_step_execution_id: "retry" });
function page(ids: string[], cursor: string | null = null): RunLogPage {
  return {
    task_run: run,
    next_cursor: cursor,
    has_more: !!cursor,
    entries: ids.map((id) => {
      const exec = id === "1" ? "first" : "retry";
      return {
        step_execution: createMockStepExecution({
          id: exec,
          task_run_id: run.id,
          started_at: time,
        }),
        session_log: {
          id,
          step_execution_id: exec,
          content: id,
          format: "harness",
          oversized: false,
          content_bytes: 1,
          inserted_at: time,
          updated_at: time,
          logical_key: null,
          item_started_at: null,
        },
      };
    }),
  };
}
const ok = (data: RunLogPage) => ({ status: "ok" as const, data });
const open = () =>
  renderHook(() => useRunLogHistory("task-1", "run", scope), {
    wrapper: StrictMode,
  });

describe("bounded run history", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
  });

  it.each([100, 100_000])("opens %i logs with one 50-row read", async (size) => {
    const ids = Array.from({ length: 50 }, (_, i) => String(size - i));
    const read = vi.spyOn(commands, "getRunLogPage").mockResolvedValue(ok(page(ids, "next")));
    const trace = vi.spyOn(commands, "getTaskRunTrace");
    const runs = vi.spyOn(commands, "getTaskRuns");
    const logs = vi.spyOn(commands, "getExecutionLogs");
    const { result } = open();
    await waitFor(() => {
      expect(result.current.busy).toBe(false);
    });
    expect(read).toHaveBeenCalledExactlyOnceWith("run", null, scope);
    expect(trace).not.toHaveBeenCalled();
    expect(runs).not.toHaveBeenCalled();
    expect(logs).not.toHaveBeenCalled();
    expect(Object.values(result.current.logsByExecutionId).flat().map((log) => log.id))
      .toEqual(ids.reverse());
  });

  it("uses the opaque cursor across tied retries, retries failures and stops at the end", async () => {
    const read = vi
      .spyOn(commands, "getRunLogPage")
      .mockResolvedValueOnce(ok(page(["4", "3"], "opaque")))
      .mockRejectedValueOnce(new Error("offline"))
      .mockResolvedValueOnce(ok(page(["2", "1"])));
    const { result } = open();
    expect(result.current.busy).toBe(true);
    await waitFor(() => {
      expect(result.current.hasMore).toBe(true);
    });
    expect(read).toHaveBeenCalledExactlyOnceWith("run", null, scope);
    act(() => {
      result.current.older();
      result.current.older();
    });
    await waitFor(() => {
      expect(result.current.failure).toBe("offline");
    });
    expect(result.current.logsByExecutionId.retry).toHaveLength(2);
    act(() => {
      result.current.retry();
    });
    await waitFor(() => {
      expect(result.current.hasMore).toBe(false);
    });
    expect(result.current.stepExecutions.map((e) => e.id)).toEqual([
      "first",
      "retry",
    ]);
    expect(
      Object.values(result.current.logsByExecutionId)
        .at(-1)
        ?.map((log) => log.id)
    ).toEqual(["2", "3", "4"]);
    act(() => {
      result.current.older();
    });
    expect(read).toHaveBeenCalledTimes(3);
    expect(read).toHaveBeenLastCalledWith("run", "opaque", scope);
  });

  it("retires an outstanding request on a run switch and renders an empty run", async () => {
    const delayed = deferred<ReturnType<typeof ok>>();
    const read = vi
      .spyOn(commands, "getRunLogPage")
      .mockReturnValueOnce(delayed.promise)
      .mockResolvedValueOnce(
        ok({ ...page([]), task_run: { ...run, id: "next" } })
      );
    const { result, rerender } = renderHook(
      (id: string) => useRunLogHistory("task-1", id, scope),
      { initialProps: "run" }
    );
    await waitFor(() => {
      expect(read).toHaveBeenCalledOnce();
    });
    rerender("next");
    await waitFor(() => {
      expect(result.current.run?.id).toBe("next");
    });
    await act(async () => {
      delayed.resolve(ok(page(["1"])));
      await delayed.promise;
    });
    expect(result.current.run?.id).toBe("next");
    expect(result.current.stepExecutions).toEqual([]);
  });

  it("keeps equal execute messages distinct during live delivery and after reopening", async () => {
    const executePage = (ids: string[]) => {
      const data = page(ids);
      for (const { step_execution, session_log } of data.entries) {
        step_execution.step_type = "execute";
        step_execution.config = null;
        session_log.content = JSON.stringify({
          version: 1, event_id: session_log.id, stream_id: "root",
          correlation: { session_id: "script", thread_id: "root", item_id: session_log.id },
          timestamp: time, semantics: "snapshot", type: "text",
          data: { text: "same-rhai-message" },
        });
      }
      return data;
    };
    const saved = executePage(["3", "2"]);
    vi.spyOn(commands, "getRunLogPage")
      .mockResolvedValueOnce(ok(executePage(["2"])))
      .mockResolvedValueOnce(ok(saved));
    const messages = (history: ReturnType<typeof useRunLogHistory>) =>
      runToThreads({ taskRun: run, ...history }).flatMap((thread) =>
        thread.turns.flatMap((turn) => turn.messages)
      );
    const first = open();
    await waitFor(() => {
      expect(messages(first.result.current)).toHaveLength(1);
    });
    const latest = saved.entries.at(0);
    if (!latest?.session_log.content) throw new Error("Missing script fixture");
    const { id, content } = latest.session_log;
    act(() => {
      events.created({
        scope,
        log_id: id,
        step_execution_id: "retry",
        session_log: { id, content, format: "harness", created_at: time, step_execution_id: "retry" },
      });
    });
    const expected = ["2", "3"].map((itemId) => ({
      itemId, type: "agent", prose: "same-rhai-message", proseFormat: "plain",
    }));
    expect(messages(first.result.current)).toMatchObject(expected);
    first.unmount();
    const reopened = open();
    await waitFor(() => {
      expect(messages(reopened.result.current)).toMatchObject(expected);
    });
  });

  it("renders a live-only delta without fetching and deduplicates redelivery", async () => {
    const read = vi
      .spyOn(commands, "getRunLogPage")
      .mockResolvedValue(ok(page(["2"])));
    const { result } = open();
    await waitFor(() => {
      expect(result.current.busy).toBe(false);
    });
    const delta = {
      scope,
      log_id: "3",
      step_execution_id: "retry",
      session_log: {
        id: "3",
        content: "streaming",
        step_execution_id: "retry",
        created_at: time,
      },
    };
    act(() => {
      events.created(delta);
      events.created(delta);
      events.created({
        ...delta,
        scope: { ...scope, project_id: "other" },
        log_id: "4",
      });
    });
    expect(
      Object.values(result.current.logsByExecutionId)
        .flat()
        .map((log) => log.content)
    ).toEqual(["2", "streaming"]);
    expect(read).toHaveBeenCalledOnce();
  });

  it("reconciles an old live revision without seeding full task history", async () => {
    const fresh = page(["2"]);
    for (const row of fresh.entries) row.session_log.content = "recovered";
    vi.spyOn(commands, "getRunLogPage")
      .mockResolvedValueOnce(ok(page(["2"])))
      .mockResolvedValueOnce(ok(fresh));
    const { result } = open();
    await waitFor(() => {
      expect(result.current.busy).toBe(false);
    });
    expect(queryClient.getQueryData(queryKeys.taskRuns.byTask(scope, "task-1"))).toBeUndefined();
    act(() => {
      events.created({
        scope, log_id: "2", step_execution_id: "retry",
        session_log: { id: "2", content: "old", step_execution_id: "retry", created_at: time },
      });
    });
    expect(Object.values(result.current.logsByExecutionId).flat().at(0)?.content).toBe("old");
    events.connected({ payload: "connected" });
    await waitFor(() => {
      expect(Object.values(result.current.logsByExecutionId).flat().at(0)?.content).toBe("recovered");
    });
  });

  it("bridges reconnect gaps and keeps a concurrent live revision exactly once", async () => {
    const delayed = deferred<ReturnType<typeof ok>>();
    const read = vi
      .spyOn(commands, "getRunLogPage")
      .mockResolvedValueOnce(ok(page(["3", "2"], "old")))
      .mockResolvedValueOnce(ok(page(["6", "5"], "bridge")))
      .mockReturnValueOnce(delayed.promise);
    const { result } = open();
    await waitFor(() => {
      expect(result.current.hasMore).toBe(true);
    });
    events.connected({ payload: "connected" });
    await waitFor(() => {
      expect(read).toHaveBeenLastCalledWith("run", "bridge", scope);
    });
    act(() => {
      events.created({
        scope,
        log_id: "3",
        step_execution_id: "retry",
        session_log: {
          id: "3",
          content: "live",
          step_execution_id: "retry",
          created_at: time,
        },
      });
      delayed.resolve(ok(page(["4", "3"], "other")));
    });
    await waitFor(() => {
      expect(result.current.busy).toBe(false);
    });
    expect(
      Object.values(result.current.logsByExecutionId)
        .at(-1)
        ?.map((log) => log.content)
    ).toEqual(["2", "live", "4", "5", "6"]);
  });
});
