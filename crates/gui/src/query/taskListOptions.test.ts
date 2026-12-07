import { useHistoryRuns } from "../hooks/useHistoryRuns";
import { useTasks } from "../hooks/useTasks";
import { beforeEach, expect, it, vi } from "vitest";
import {
  commands,
  type ProjectScope,
  type Task,
  type TaskChangedEvent,
} from "../bindings";
import { createMockTask } from "../test/test-utils";
import { queryClient } from "./queryClient";
import { act, renderHook, waitFor } from "@testing-library/react";
import { taskListOptions } from "./taskListOptions";
import { useTaskChangeListener } from "../hooks/useTaskChangeListener";
import { recoverAccountConnection } from "../hooks/useAccountReconnect";
import { initializeProjectScope } from "../stores/projectSelection";

const { listen } = vi.hoisted(() => ({ listen: vi.fn() }));
vi.mock("../bindings", async (original) => {
  const actual = await original<typeof import("../bindings")>();
  return {
    ...actual,
    events: {
      taskChangedEvent: { listen },
      taskStepChangedEvent: { listen: async () => () => {} },
      taskRunStepChangedEvent: { listen: async () => () => {} },
    },
  };
});
const a = { connection_id: "one", project_id: "a" };
const b = { connection_id: "one", project_id: "b" };
const task = (title: string) => createMockTask({ id: "shared", title });
function change(
  scope: ProjectScope,
  projection: Task | null
): TaskChangedEvent {
  return {
    scope,
    task_id: "shared",
    task: projection,
    change_type: projection ? "Updated" : "Deleted",
    previous: null,
    level: null,
    current_step_id: null,
    workflow_id: null,
    archived: null,
  };
}

beforeEach(() => {
  vi.restoreAllMocks();
  queryClient.clear();
  initializeProjectScope(a);
  listen.mockReset().mockResolvedValue(() => {});
  vi.spyOn(commands, "listProjectNotifications").mockResolvedValue({
    status: "ok",
    data: { notifications: [], has_more: false },
  });
  renderHook(() => useTaskChangeListener());
});

it("shares an unfiltered read between the task list and chat titles", async () => {
  const read = vi
    .spyOn(commands, "listTasks")
    .mockResolvedValue({ status: "ok", data: [task("Shared title")] });
  const { result } = renderHook(() => ({
    list: useTasks().tasks,
    titles: useHistoryRuns({
      enabled: false,
      backgroundProjectId: a.project_id,
      showCompleted: false,
      searchQuery: "",
    }).tasksById,
  }));
  await waitFor(() => {
    expect(result.current.list[0]?.title).toBe("Shared title");
    expect(result.current.titles.get("shared")?.title).toBe("Shared title");
  });
  expect(read).toHaveBeenCalledExactlyOnceWith(null, a);
});

it("applies a background rename and deletion racing initial reads only to the owning project", async () => {
  let finish!: (value: Awaited<ReturnType<typeof commands.listTasks>>) => void;
  vi.spyOn(commands, "listTasks")
    .mockResolvedValueOnce({ status: "ok", data: [task("A")] })
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        })
    );
  await queryClient.fetchQuery(taskListOptions(a));
  const pending = queryClient.fetchQuery(taskListOptions(b));
  listen.mock.calls[0][0]({ payload: change(b, task("renamed B")) });
  listen.mock.calls[0][0]({ payload: change(b, null) });
  expect(queryClient.getQueryData(taskListOptions(b).queryKey)).toBeUndefined();
  finish({ status: "ok", data: [task("old B")] });
  await pending;
  expect(queryClient.getQueryData(taskListOptions(b).queryKey)).toEqual([]);
  expect(queryClient.getQueryData(taskListOptions(a).queryKey)?.[0].title).toBe(
    "A"
  );
  listen.mock.calls[0][0]({ payload: change(b, task("new B")) });
  expect(queryClient.getQueryData(taskListOptions(b).queryKey)?.[0].title).toBe(
    "new B"
  );
});

it("updates background chat titles from events and ignores older updates without rereading", async () => {
  const newest = { ...task("current"), updated_at: "2026-01-02T00:00:00Z" };
  const read = vi.spyOn(commands, "listTasks").mockResolvedValue({
    status: "ok",
    data: [newest],
  });
  const { result } = renderHook(() =>
    useHistoryRuns({
      enabled: false,
      backgroundProjectId: b.project_id,
      showCompleted: false,
      searchQuery: "",
    })
  );
  const title = () => result.current.tasksById.get("shared")?.title;
  await waitFor(() => expect(title()).toBe("current"));
  act(() => {
    listen.mock.calls[0][0]({
      payload: change(b, {
        ...newest,
        title: "renamed",
        updated_at: "2026-01-03T00:00:00Z",
      }),
    });
    listen.mock.calls[0][0]({ payload: change(b, newest) });
    listen.mock.calls[0][0]({ payload: change(a, task("other project")) });
  });
  await waitFor(() => expect(title()).toBe("renamed"));
  expect(read).toHaveBeenCalledExactlyOnceWith(null, b);
});

it("recovers both retained projects and leaves evicted and other-connection snapshots alone", async () => {
  const read = vi
    .spyOn(commands, "listTasks")
    .mockImplementation(async (_filter, scope) => ({
      status: "ok",
      data: [task(scope!.connection_id + scope!.project_id)],
    }));
  const foreign = { ...a, connection_id: "two" };
  await Promise.all(
    [a, b, foreign].map((scope) =>
      queryClient.fetchQuery(taskListOptions(scope))
    )
  );
  read.mockClear();
  recoverAccountConnection();
  await waitFor(() => expect(read).toHaveBeenCalledTimes(2));
  expect(read.mock.calls).toEqual([
    [null, a],
    [null, b],
  ]);
  queryClient.removeQueries({ queryKey: taskListOptions(b).queryKey });
  listen.mock.calls[0][0]({ payload: change(b, task("evicted")) });
  expect(queryClient.getQueryData(taskListOptions(b).queryKey)).toBeUndefined();
});
