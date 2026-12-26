import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ProjectScope, Task, TaskChangedEvent } from "../../bindings";
import { KanbanCard } from "../KanbanBoard/KanbanCard";
import { TaskDetailHeader } from "../TaskDetail/TaskDetailHeader";
import { TaskRelationsEditor } from "../TaskDetail/TaskRelationsEditor";
import { TaskTreeNode } from "../TaskList/TaskTreeNode";
import { HistoryTicketGroup } from "../ChatWindow/HistoryTicketGroup";
import { VtbEntityCopyProvider, VtbEntityLink } from "./VtbEntityLink";
import { parseVtbEntityHref } from "./vtbEntityLinkTarget";
import { useTaskChangeListener } from "../../hooks/useTaskChangeListener";
import { useTasks } from "../../hooks/useTasks";
import { useTask } from "../../hooks/useTask";
import { invalidateProjectTasksAfterBackfill, queryClient, queryKeys } from "../../query";
import { initializeProjectScope } from "../../stores/projectSelection";
import { createMockTask } from "../../test/test-utils";
import { mergeLatestTask } from "../../utils/taskMerge";

const SCOPE: ProjectScope = { connection_id: "conn-keys", project_id: "proj-keys" };
const NOOP_LOCATION = { status: "unassigned" as const, workflowId: null, workflowName: null, stepId: null, stepName: null, stepType: null };
const NOOP_RUN_CONTROLS = { hasActiveRun: false, isStopping: false, runDisabled: false, showStop: false, stopDisabled: false };

const mocks = vi.hoisted(() => ({
  taskChangedHandler: null as ((event: { payload: TaskChangedEvent }) => void) | null,
  listTasks: vi.fn(),
  getTask: vi.fn(),
}));

vi.mock("../../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../bindings")>();
  return {
    ...actual,
    commands: { ...actual.commands, listTasks: mocks.listTasks, getTask: mocks.getTask },
    events: {
      ...actual.events,
      taskChangedEvent: {
        listen: vi.fn((handler: (event: { payload: TaskChangedEvent }) => void) => {
          mocks.taskChangedHandler = handler;
          return Promise.resolve(() => { mocks.taskChangedHandler = null; });
        }),
      },
      taskStepChangedEvent: { listen: vi.fn(() => Promise.resolve(() => {})) },
      taskRunStepChangedEvent: { listen: vi.fn(() => Promise.resolve(() => {})) },
    },
  };
});

function installClipboardMock() {
  const writeText = vi.fn().mockResolvedValue(undefined);
  Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  return writeText;
}

async function clickAsync(element: Element) {
  await act(async () => {
    fireEvent.click(element);
    await Promise.resolve();
  });
}

function LiveTaskSurface({ taskId }: { taskId: string }) {
  useTaskChangeListener();
  const { tasks } = useTasks();
  const { task } = useTask(taskId, SCOPE);
  return (
    <div>
      {tasks.map((item) => (
        <TaskTreeNode
          key={item.id}
          node={{ task: item, has_blockers: false, blocker_count: 0, children: [] }}
          depth={0}
          selectedTaskId={taskId}
        />
      ))}
      {task && (
        <TaskDetailHeader
          taskData={task}
          taskLocation={NOOP_LOCATION}
          crossProjectLabel={null}
          onTitleSave={vi.fn(() => Promise.resolve())}
          runControls={NOOP_RUN_CONTROLS}
          isRunningWorkflow={false}
          isWorkflowRunRequested={false}
          isStoppingWorkflow={false}
          onRunWorkflow={vi.fn()}
          onStopWorkflow={vi.fn()}
          onOpenDelete={vi.fn()}
        />
      )}
    </div>
  );
}

describe("Readable task keys across GUI surfaces", () => {
  beforeEach(() => {
    queryClient.clear();
    initializeProjectScope(SCOPE);
    mocks.taskChangedHandler = null;
    mocks.listTasks.mockReset();
    mocks.getTask.mockReset();
  });

  it("renders VTB-N with preserved level/selected styles on prefixed tasks and falls back to 8-char UUIDs on unprefixed tasks", async () => {
    const writeText = installClipboardMock();
    const keyed = createMockTask({
      id: "11112222-3333-4444-5555-666677778888",
      number: 12,
      key: "VTB-12",
      title: "Keyed ticket",
      level: "ticket",
      dependency_ids: ["aaaa1111-2222-3333-4444-555566667777"],
    });
    const blocker = createMockTask({
      id: "aaaa1111-2222-3333-4444-555566667777",
      number: 5,
      key: "VTB-5",
      title: "Keyed epic blocker",
      level: "epic",
    });
    const unprefixed = createMockTask({
      id: "99998888-7777-6666-5555-444433332222",
      number: null,
      key: null,
      title: "Unprefixed task",
      level: "task",
    });

    render(
      <QueryClientProvider client={queryClient}>
        <TaskTreeNode node={{ task: keyed, has_blockers: true, blocker_count: 1, children: [] }} depth={0} selectedTaskId={keyed.id} />
        <KanbanCard task={keyed} isSelected />
        <KanbanCard task={unprefixed} />
        <TaskRelationsEditor task={keyed} scope={SCOPE} allTasks={[keyed, blocker, unprefixed]} dependentIds={[]} picking={null} onPickingChange={vi.fn()} onChanged={vi.fn()} />
        <HistoryTicketGroup
          projectId={SCOPE.project_id}
          group={{ id: `ticket:${keyed.id}`, ticketId: keyed.id, ticketKey: keyed.key, label: keyed.title, sessions: [] }}
          rows={[]}
          expanded={false}
          onToggle={vi.fn()}
        />
      </QueryClientProvider>
    );

    const treeId = screen.getByTestId("task-tree-node-id");
    expect(treeId).toHaveTextContent("VTB-12");
    expect(treeId).toHaveClass("c-id-chip", "t-id");
    expect(screen.getByTestId("task-tree-node-level-glyph")).toHaveAttribute("data-level", "ticket");
    expect(screen.getByTestId("task-tree-node-level-glyph")).toHaveAttribute("data-accent", "true");

    const kanbanIds = screen.getAllByTestId("kanban-card-id");
    const firstKanban = kanbanIds.at(0);
    const secondKanban = kanbanIds.at(1);
    if (!firstKanban || !secondKanban) throw new Error("Expected two kanban card IDs");
    expect(firstKanban).toHaveTextContent("VTB-12");
    expect(secondKanban).toHaveTextContent("99998888");
    expect(screen.getByTestId(`relation-task-${blocker.id}`)).toHaveTextContent("VTB-5");
    expect(screen.getByRole("button", { name: "Keyed ticket" })).toHaveTextContent("VTB-12");

    await clickAsync(firstKanban);
    expect(writeText).toHaveBeenLastCalledWith("VTB-12");
    await clickAsync(secondKanban);
    expect(writeText).toHaveBeenLastCalledWith(unprefixed.id);
  });

  it("renders realtime task_created and task_updated keys without refetch and updates cached records in place without remounting", async () => {
    const writeText = installClipboardMock();
    const existingId = "22223333-4444-5555-6666-777788889999";
    const createdId = "33334444-5555-6666-7777-888899990000";
    const unnumbered = createMockTask({ id: existingId, number: null, key: null, title: "Existing task", level: "ticket", updated_at: "2026-10-19T12:00:00Z" });

    queryClient.setQueryDefaults(queryKeys.tasks.all(SCOPE), { staleTime: 60_000 });
    queryClient.setQueryData(queryKeys.tasks.list(SCOPE, null), [unnumbered]);
    queryClient.setQueryData(queryKeys.tasks.detail(SCOPE, existingId), unnumbered);

    render(<QueryClientProvider client={queryClient}><LiveTaskSurface taskId={existingId} /></QueryClientProvider>);

    const treeChipBefore = screen.getByTestId("task-tree-node-id");
    const detailChipBefore = screen.getByTestId("task-detail-id");
    expect(treeChipBefore).toHaveTextContent("22223333");
    expect(detailChipBefore).toHaveTextContent("22223333");

    await clickAsync(treeChipBefore);
    expect(writeText).toHaveBeenLastCalledWith(existingId);

    const createdTask: Task = createMockTask({ id: createdId, number: 7, key: "VTB-7", title: "Created realtime task", level: "task", updated_at: "2026-10-19T12:01:00Z" });
    act(() => {
      mocks.taskChangedHandler?.({
        payload: { scope: SCOPE, task_id: createdId, change_type: "Created", task: createdTask, current_step_id: null, workflow_id: null, level: "task", archived: false },
      });
    });

    await waitFor(() => { expect(screen.getAllByTestId("task-tree-node-id")).toHaveLength(2); });
    expect(screen.getAllByTestId("task-tree-node-id").at(1)).toHaveTextContent("VTB-7");

    const updatedTask: Task = { ...unnumbered, number: 9, key: "VTB-9", updated_at: "2026-10-19T12:02:00Z" };
    act(() => {
      mocks.taskChangedHandler?.({
        payload: { scope: SCOPE, task_id: existingId, change_type: "Updated", task: updatedTask, current_step_id: null, workflow_id: null, level: "ticket", archived: false },
      });
    });

    await waitFor(() => {
      expect(screen.getAllByTestId("task-tree-node-id").at(0)).toHaveTextContent("VTB-9");
      expect(screen.getByTestId("task-detail-id")).toHaveTextContent("VTB-9");
    });
    const treeChipAfter = screen.getAllByTestId("task-tree-node-id").at(0);
    if (!treeChipAfter) throw new Error("Expected tree chip after update");
    const detailChipAfter = screen.getByTestId("task-detail-id");
    expect(treeChipAfter).toBe(treeChipBefore);
    expect(detailChipAfter).toBe(detailChipBefore);

    await clickAsync(treeChipAfter);
    await clickAsync(detailChipAfter);
    expect(writeText).toHaveBeenNthCalledWith(2, "VTB-9");
    expect(writeText).toHaveBeenNthCalledWith(3, "VTB-9");
    expect(mocks.listTasks).not.toHaveBeenCalled();
    expect(mocks.getTask).not.toHaveBeenCalled();
  });

  it("keeps UUID link targets on VtbEntityLink while updating copy value when cached task gains a key", async () => {
    const writeText = installClipboardMock();
    const taskId = "44445555-6666-7777-8888-999900001111";
    const onOpen = vi.fn();
    const target = parseVtbEntityHref(`vtb://ticket/${taskId}`);
    if (!target) throw new Error("Expected valid vtb entity target");

    queryClient.setQueryData(queryKeys.tasks.list(SCOPE, null), [createMockTask({ id: taskId, number: null, key: null, title: "Linked" })]);

    render(
      <QueryClientProvider client={queryClient}>
        <VtbEntityCopyProvider>
          <VtbEntityLink target={target} onOpen={onOpen}>Linked ticket</VtbEntityLink>
        </VtbEntityCopyProvider>
      </QueryClientProvider>
    );

    const link = screen.getByRole("link");
    expect(link).toHaveAttribute("href", `/tasks?taskId=${taskId}`);
    expect(link).toHaveAttribute("data-vtb-entity-id", taskId);
    expect(link).toHaveAttribute("data-full-id", taskId);

    await clickAsync(screen.getByRole("button", { name: "Copy full ticket ID" }));
    expect(writeText).toHaveBeenLastCalledWith(taskId);

    act(() => {
      queryClient.setQueryData(queryKeys.tasks.list(SCOPE, null), [createMockTask({ id: taskId, number: 18, key: "VTB-18", title: "Linked" })]);
    });

    expect(screen.getByRole("link")).toBe(link);
    expect(link).toHaveAttribute("href", `/tasks?taskId=${taskId}`);
    expect(link).toHaveAttribute("data-vtb-entity-id", taskId);

    await clickAsync(screen.getByRole("button", { name: "Copy ticket key" }));
    expect(writeText).toHaveBeenLastCalledWith("VTB-18");

    fireEvent.click(link);
    expect(onOpen).toHaveBeenCalledWith(target);
  });

  it("preserves task key and number when merging task updates", () => {
    const olderKeyed = createMockTask({ id: "55556666-7777-8888-9999-000011112222", number: 21, key: "VTB-21", updated_at: "2026-10-19T12:00:00Z" });
    const newerUnkeyed = createMockTask({ id: "55556666-7777-8888-9999-000011112222", number: null, key: null, title: "Renamed", updated_at: "2026-10-19T12:05:00Z" });
    const merged = mergeLatestTask(newerUnkeyed, olderKeyed);
    expect(merged.title).toBe("Renamed");
    expect(merged.number).toBe(21);
    expect(merged.key).toBe("VTB-21");
  });

  it("refreshes inactive cached project tasks after backfill so switching back displays and copies keys without remounting", async () => {
    const writeText = installClipboardMock();
    const otherScope: ProjectScope = { connection_id: "conn-keys", project_id: "proj-other" };
    const taskId = "66667777-8888-9999-0000-111122223333";
    const unnumbered = createMockTask({ id: taskId, number: null, key: null, title: "Backfilled task", level: "ticket" });
    const backfilled: Task = { ...unnumbered, number: 14, key: "BF-14" };
    const readyKey = queryKeys.tasks.ready(SCOPE);
    const inactiveDetailKey = queryKeys.tasks.detail(SCOPE, "inactive-task-id");
    const currentProjectKey = queryKeys.currentProject(SCOPE);
    const listReady = vi.fn(() => Promise.resolve([backfilled]));

    mocks.listTasks.mockImplementation((_filter: unknown, scope: ProjectScope | null) =>
      Promise.resolve({ status: "ok", data: scope?.project_id === SCOPE.project_id ? [backfilled] : [] })
    );
    mocks.getTask.mockImplementation((_id: string, scope: ProjectScope | null) =>
      Promise.resolve({ status: "ok", data: scope?.project_id === SCOPE.project_id ? backfilled : unnumbered })
    );

    queryClient.setQueryData(queryKeys.tasks.list(SCOPE, null), [unnumbered]);
    queryClient.setQueryData(queryKeys.tasks.detail(SCOPE, taskId), unnumbered);
    queryClient.setQueryData(inactiveDetailKey, createMockTask({ id: "inactive-task-id", number: null, key: null }));
    queryClient.setQueryData(currentProjectKey, { slug: "proj-keys", path: "/work/proj-keys" });
    await queryClient.fetchQuery({ queryKey: readyKey, queryFn: listReady });
    listReady.mockClear();

    const view = render(<QueryClientProvider client={queryClient}><LiveTaskSurface taskId={taskId} /></QueryClientProvider>);

    expect(await screen.findByTestId("task-tree-node-id")).toHaveTextContent("66667777");
    expect(screen.getByTestId("task-detail-id")).toHaveTextContent("66667777");

    // Switch away so SCOPE becomes an inactive cached project.
    act(() => { initializeProjectScope(otherScope); });
    await act(async () => { await invalidateProjectTasksAfterBackfill(SCOPE.project_id); });

    // Inactive queries are marked stale without running unscoped listReady against otherScope.
    expect(listReady).not.toHaveBeenCalled();
    expect(queryClient.getQueryState(readyKey)?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(queryKeys.tasks.list(SCOPE, null))?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(inactiveDetailKey)?.isInvalidated).toBe(true);
    expect(queryClient.getQueryState(currentProjectKey)?.isInvalidated).toBe(false);

    // Switch back without remounting LiveTaskSurface.
    act(() => { initializeProjectScope(SCOPE); });

    await waitFor(() => {
      expect(screen.getByTestId("task-tree-node-id")).toHaveTextContent("BF-14");
      expect(screen.getByTestId("task-detail-id")).toHaveTextContent("BF-14");
    });

    await clickAsync(screen.getByTestId("task-tree-node-id"));
    await clickAsync(screen.getByTestId("task-detail-id"));
    expect(writeText).toHaveBeenNthCalledWith(1, "BF-14");
    expect(writeText).toHaveBeenNthCalledWith(2, "BF-14");
    view.unmount();
  });
});
