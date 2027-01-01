import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, expect, test, vi } from "vitest";
import type { RunExecutionsPage, RunTreePage } from "../bindings";
import type { AutomatedConversation } from "../chat/conversation";
import { queryClient, queryKeys } from "../query";
import { reloadRunHistory } from "../query/runHistoryQueries";
import { removeTaskFromQueryCache } from "../query/serverCache";
import { testProjectScope } from "../test/projectScope";
import { createMockTaskRun } from "../test/test-utils";
import { useRunHistory } from "./useRunHistory";

type Reply<T> =
  | { status: "ok"; data: T }
  | { status: "error"; error: { message: string } };
const mocks = vi.hoisted(() => ({ tree: vi.fn(), executions: vi.fn() }));
vi.mock("../bindings", async (original) => ({
  ...(await original<typeof import("../bindings")>()),
  commands: {
    getRunTreePage: mocks.tree,
    getRunExecutionsPage: mocks.executions,
  },
}));

const conversation: AutomatedConversation = {
  kind: "automated",
  scope: testProjectScope,
  taskId: "task-1",
  runId: "child",
};
const project_id = testProjectScope.project_id;
const root = createMockTaskRun({ id: "root", project_id });
const run = createMockTaskRun({
  id: "child",
  project_id,
  root_task_run_id: "root",
  parent_task_run_id: "root",
});
const offline = { status: "error" as const, error: { message: "offline" } };
const ok = <T>(data: T): Reply<T> => ({ status: "ok", data });
const tree = (page: Partial<RunTreePage> = {}) =>
  ok({ runs: [run, root], next_cursor: null, ...page });
const executions = (page: Partial<RunExecutionsPage> = {}) =>
  ok({ run, executions: [], next_cursor: null, ...page });

beforeEach(() => {
  queryClient.clear();
  mocks.tree.mockReset().mockResolvedValue(tree());
  mocks.executions.mockReset().mockResolvedValue(executions());
});

async function read(status: string) {
  const { result } = renderHook(() => useRunHistory(conversation));
  await waitFor(() => {
    expect(result.current.status).toBe(status);
  });
  return result;
}

test("a child run reads the tree of its root", async () => {
  const result = await read("ready");

  expect(mocks.tree).toHaveBeenCalledWith("root", null, testProjectScope);
  expect(result.current).toMatchObject({
    data: { run, parentRun: { id: "root" }, visits: [], otherChildRuns: [] },
    staleReason: null,
  });
});

test("a failed reload keeps the history and says it is stale until a retry", async () => {
  const result = await read("ready");
  mocks.tree.mockResolvedValue(offline);
  act(() => {
    reloadRunHistory(testProjectScope, run.id, run);
  });
  await waitFor(() => {
    expect(result.current).toMatchObject({
      status: "ready",
      staleReason: "offline",
    });
  });

  mocks.tree.mockResolvedValue(tree());
  act(() => {
    if (result.current.status === "ready") result.current.retry();
  });
  await waitFor(() => {
    expect(result.current).toMatchObject({ staleReason: null, data: { run } });
  });
});

test.each([
  ["offline", () => mocks.executions.mockResolvedValue(offline)],
  [
    "repeats a page",
    () => mocks.tree.mockResolvedValue(tree({ next_cursor: "same" })),
  ],
  [
    "another project",
    () =>
      mocks.executions.mockResolvedValue(
        executions({ run: { ...run, project_id: "project-b" } })
      ),
  ],
  [
    "another run",
    () =>
      mocks.tree.mockResolvedValue(
        tree({ runs: [createMockTaskRun({ id: "stranger", project_id })] })
      ),
  ],
])("history that fails with '%s' is not shown", async (message, arrange) => {
  arrange();

  const result = await read("failed");

  expect(result.current).toMatchObject({
    message: expect.stringContaining(message) as string,
  });
});

test("an event without its run, and a deleted task, reload the trees of the project", async () => {
  await read("ready");
  const reads = () => mocks.tree.mock.calls.length;

  act(() => {
    reloadRunHistory(testProjectScope, "unknown", null);
  });
  await waitFor(() => {
    expect(reads()).toBe(2);
  });

  queryClient.setQueryData(
    queryKeys.tasks.detail(testProjectScope, "task-2"),
    undefined
  );
  act(() => {
    removeTaskFromQueryCache("task-2", testProjectScope);
  });
  await waitFor(() => {
    expect(reads()).toBe(3);
  });
});
