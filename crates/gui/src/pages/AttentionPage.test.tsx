import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StepExecution, Task, TaskRun } from "../bindings";
import { KanbanCard } from "../components/KanbanBoard/KanbanCard";
import { TaskDetailSummary } from "../components/TaskDetail/TaskDetailSummary";
import { TaskTreeView } from "../components/TaskList/TaskTreeView";
import { TaskSummaryProvider } from "../components/TaskSummary/TaskSummaryProvider";
import { useTaskChangeListener } from "../hooks/useTaskChangeListener";
import { useTaskRunChangeListener } from "../hooks/useTaskRunChangeListener";
import { SELECTED_PROJECT_TARGET } from "../query/projectTarget";
import { useChatStore, type ChatMessage, type ChatSession } from "../stores/chatStore";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { useUIStore } from "../stores/uiStore";
import {
  act,
  createMockStep,
  createMockStepExecution,
  createMockTask,
  createMockTaskRun,
  createMockTaskRunControls,
  createMockWorkflow,
  fireEvent,
  render,
  screen,
  testProjectScope,
  waitFor,
  within,
} from "../test/test-utils";
import { emptyChatAssociation } from "../utils/chatAssociation/defaultWorktree";
import { AttentionPage } from "./AttentionPage";

const backend = vi.hoisted(() => ({
  tasks: [] as Task[],
  runs: [] as TaskRun[],
  executions: [] as StepExecution[],
  historyFails: false,
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
}));

vi.mock("../bindings", () => {
  const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
  const listen = (name: string) => ({
    listen: (handler: (event: { payload: unknown }) => void) => {
      backend.handlers.set(name, handler);
      return Promise.resolve(() => backend.handlers.delete(name));
    },
  });

  return {
    commands: {
      listProjectNotifications: () => ok({ notifications: [], has_more: false }),
      listTasks: () => ok(backend.tasks),
      getTaskRuns: (taskId: string) => ok(backend.runs.filter((run) => run.task_id === taskId)),
      getExecution: (id: string) => ok(backend.executions.find((execution) => execution.id === id) ?? null),
      getStep: (id: string) => ok(createMockStep({ id, workflow_id: "wf", name: "write_tests" })),
      listWorkflows: () => ok([createMockWorkflow({ id: "wf", name: "Build" })]),
      getTaskRunHistory: () =>
        backend.historyFails
          ? Promise.resolve({ status: "error", error: "offline" })
          : ok({
              entries: backend.runs.map((task_run) => ({ task_run, task: backend.tasks.find(({ id }) => id === task_run.task_id) })),
              has_more: false,
              hidden_completed_count: 0,
            }),
    },
    events: Object.fromEntries(
      ["taskChangedEvent", "taskStepChangedEvent", "taskRunStepChangedEvent", "taskRunChangedEvent"].map((name) => [name, listen(name)])
    ),
  };
});

const minutesAgo = (minutes: number) => new Date(Date.now() - minutes * 60_000 - 5_000).toISOString();

const place = { workflow_id: "wf", current_step_id: "step", parent_id: null };

function taskWithRun(id: string, run: Partial<TaskRun>, execution: Partial<StepExecution> = {}): Task {
  const taskRun = createMockTaskRun({ id: `run-${id}`, task_id: id, latest_step_execution_id: `exec-${id}`, ...run });
  const isActive = taskRun.status !== "failed";

  backend.runs.push(taskRun);
  backend.executions.push(createMockStepExecution({ id: `exec-${id}`, task_id: id, task_run_id: taskRun.id, step_name: "write_tests", ...execution }));

  return createMockTask({ ...place, id, title: `Task ${id}`, run_controls: isActive ? createMockTaskRunControls(taskRun) : null });
}

const gated = () =>
  taskWithRun("gated", { status: "waiting" }, {
    step_type: "human_input",
    started_at: minutesAgo(14),
    config: { question: "Ship the new schema?", output_schema: {} },
  });
const failed = () =>
  taskWithRun("failed", {
    status: "failed",
    ended_at: minutesAgo(125),
    outcome_kind: "retry_exhausted",
    outcome_context: { current_attempt: 3, max_attempts: 3 },
  });
const running = () => taskWithRun("running", { status: "executing", started_at: minutesAgo(3) });

function chatAskingPermission(ticketId: string): ChatSession {
  const message: ChatMessage = {
    kind: "permission_request",
    requestId: "request",
    toolName: "Bash",
    message: "Bash needs approval",
    timestamp: minutesAgo(1),
  };

  return {
    id: "chat",
    label: "Chat",
    messages: [message],
    status: "open",
    harness: "claude",
    backendSessionId: "backend",
    providerResumeId: null,
    lifecycle: "idle",
    association: { ...emptyChatAssociation, ticketId },
  };
}

function LiveAttentionPage() {
  useTaskChangeListener();
  useTaskRunChangeListener();
  return <AttentionPage />;
}

const rowIds = (section: string) =>
  within(screen.getByTestId(`attention-section-${section}`))
    .getAllByTestId("attention-row")
    .map((row) => row.dataset.taskId);

const rowOf = (taskId: string) => {
  const row = screen.getAllByTestId("attention-row").find((candidate) => candidate.dataset.taskId === taskId);
  if (!row) throw new Error(`No row for ${taskId}`);
  return within(row);
};

function finishRun(task: Task) {
  const run = backend.runs.find(({ task_id }) => task_id === task.id);
  const completed = { ...run, status: "completed", ended_at: minutesAgo(0), updated_at: new Date(Date.now() + 1000).toISOString() };

  backend.handlers.get("taskRunChangedEvent")?.({
    payload: {
      scope: testProjectScope,
      task_id: task.id,
      task_run: completed,
      run_controls: { kind: "present", controls: { active_run: null, runnable: true, stoppable: false, disabled_reason_code: null, disabled_reason: null } },
    },
  });
}

describe("AttentionPage", () => {
  beforeEach(() => {
    resetProjectScopedStores();
    useChatStore.setState({ sessions: {} });
    Object.assign(backend, { tasks: [], runs: [], executions: [], historyFails: false });
    backend.handlers.clear();
    vi.spyOn(console, "debug").mockImplementation(() => undefined);
  });

  it("ranks a permission prompt, a failure and a gate above running work, each with its reason and action", async () => {
    const asking = createMockTask({ ...place, id: "asking", title: "Task asking" });
    backend.tasks = [running(), gated(), failed(), asking];
    useChatStore.setState({ sessions: { chat: chatAskingPermission("asking") } });

    render(<AttentionPage />);

    await waitFor(() => { expect(rowIds("needs-you")).toEqual(["asking", "failed", "gated"]); });
    expect(rowIds("running")).toEqual(["running"]);

    expect(rowOf("asking").getByTestId("task-summary")).toHaveTextContent("Needs an answer: Allow Bash? · 1m · Build › Write tests");
    expect(rowOf("failed").getByTestId("task-summary")).toHaveTextContent("Error: Write tests failed after 3 attempts · 2h");
    expect(rowOf("gated").getByTestId("task-summary")).toHaveTextContent("Needs you: Ship the new schema? · 14m");
    expect(rowOf("running").getByTestId("task-summary")).toHaveTextContent("Build › Write tests · running 3m");

    const actions = screen.getAllByTestId("task-summary-action").map((action) => action.dataset.action);
    expect(actions).toEqual(["open-chat", "open-run", "answer-gate"]);
  });

  it("opens the failed run beside the page and the gate in the task panel", async () => {
    backend.tasks = [gated(), failed()];
    render(<AttentionPage />);

    fireEvent.click(await screen.findByRole("button", { name: "Answer: Task gated" }));
    expect(useUIStore.getState().project.selection).toMatchObject({ type: "task", taskId: "gated" });

    fireEvent.click(await screen.findByRole("button", { name: "Open run: Task failed" }));
    expect(useChatStore.getState().panelOpen).toBe(true);
    expect(useUIStore.getState().chrome.chatPanelPresentation).toBe("compact");
  });

  it("drops an answered gate from the list without a reload", async () => {
    const task = gated();
    backend.tasks = [task, running()];
    render(<LiveAttentionPage />);
    await waitFor(() => { expect(rowIds("needs-you")).toEqual(["gated"]); });

    act(() => { finishRun(task); });

    await waitFor(() => { expect(screen.queryByTestId("attention-section-needs-you")).toBeNull(); });
    expect(screen.getByText("No task needs you right now.")).toBeInTheDocument();
    expect(rowIds("running")).toEqual(["running"]);
  });

  it("keeps rows in place under the pointer and offers the change instead", async () => {
    const task = gated();
    backend.tasks = [task, running()];
    render(<LiveAttentionPage />);
    await waitFor(() => { expect(rowIds("needs-you")).toEqual(["gated"]); });

    fireEvent.pointerEnter(screen.getByTestId("attention-list"));
    act(() => { finishRun(task); });

    expect(await screen.findByRole("button", { name: "Show 1 change" })).toBeInTheDocument();
    expect(rowIds("needs-you")).toEqual(["gated"]);

    fireEvent.click(screen.getByRole("button", { name: "Show 1 change" }));
    expect(screen.queryByTestId("attention-section-needs-you")).toBeNull();
  });

  it("ignores a failure that a later run replaced", async () => {
    const task = failed();
    backend.runs.push(createMockTaskRun({ id: "later", task_id: task.id, status: "completed", inserted_at: new Date(Date.now() + 1000).toISOString() }));
    backend.tasks = [task, running()];

    render(<AttentionPage />);

    await waitFor(() => { expect(rowIds("running")).toEqual(["running"]); });
    expect(screen.queryByTestId("attention-section-needs-you")).toBeNull();
  });

  it("says nothing needs you only when every run could be checked", async () => {
    const view = render(<AttentionPage />);
    expect(await screen.findByText("No task needs you")).toBeInTheDocument();

    view.unmount();
    resetProjectScopedStores();
    backend.historyFails = true;
    render(<AttentionPage />);

    expect(await screen.findByRole("alert")).toHaveTextContent("Some runs could not be checked");
    expect(screen.queryByText("No task needs you")).toBeNull();
  });

  it("points at a waiting chat that belongs to no task", async () => {
    useChatStore.setState({ sessions: { chat: chatAskingPermission("elsewhere") } });

    render(<AttentionPage />);

    expect(await screen.findByRole("button", { name: "1 chat without a task needs you" })).toBeInTheDocument();
    expect(screen.queryByTestId("attention-row")).toBeNull();
  });

  it("shows one task with the same line on every surface", async () => {
    const task = gated();
    backend.tasks = [task];

    render(
      <>
        <AttentionPage />
        <TaskSummaryProvider>
          <TaskTreeView hierarchy={[{ task, has_blockers: false, blocker_count: 0, children: [] }]} isLoading={false} error={null} />
          <KanbanCard task={task} />
        </TaskSummaryProvider>
        <TaskDetailSummary task={task} target={SELECTED_PROJECT_TARGET} scope={testProjectScope} />
      </>
    );

    await waitFor(() => { expect(screen.getAllByTestId("task-summary")).toHaveLength(4); });
    await waitFor(() => {
      const lines = new Set(screen.getAllByTestId("task-summary").map((line) => line.textContent));
      expect([...lines]).toEqual(["Needs you: Ship the new schema? · 14m · Build › Write tests"]);
    });
  });
});
