import { useEffect } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PipelineSummary, Step, Task, Workflow } from "../bindings";
import {
  usePipelineSummarySync,
  useStepChangeListener,
  useTaskChangeListener,
  useWorkflowChangeListener,
} from "../hooks";
import { TasksPage } from "../pages/TasksPage";
import { useUIStore } from "../stores/uiStore";
import { makePipelineStep, makePipelineWorkflow } from "../test/pipelineFixtures";
import {
  act,
  createMockStep,
  createMockTask,
  createMockWorkflow,
  render,
  screen,
  testProjectScope,
  waitFor,
  within,
} from "../test/test-utils";
import { NO_FACTORY_SCOPE } from "../utils/workflowFactory";
import { GlobalEntityPanelHost } from "./GlobalEntityPanelHost";
import { KanbanBoard } from "./KanbanBoard";
import { WorkflowAtlas } from "./WorkflowAtlas";

/**
 * Task, workflow and step events rendered by the list, board, pipeline and
 * detail panels. Only the daemon boundary is replaced: every command answers
 * with the state from before the change, so a surface that shows the change
 * took it from the event.
 */
const daemon = vi.hoisted(() => ({
  tasks: [] as Task[],
  workflows: [] as Workflow[],
  steps: [] as Step[],
  summary: { workflows: [] } as PipelineSummary,
  handlers: new Map<string, Set<(event: { payload: unknown }) => void>>(),
}));

vi.mock("../bindings", async (importOriginal) => {
  const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
  const byId = (rows: { id?: string | null }[], id: string) => {
    const row = rows.find((candidate) => candidate.id === id);
    return row ? ok(row) : Promise.resolve({ status: "error", error: { message: `No ${id}` } });
  };
  const answers: Record<string, (id: string) => Promise<unknown>> = {
    listTasks: () => ok(daemon.tasks),
    getTask: (id) => byId(daemon.tasks, id),
    listWorkflows: () => ok(daemon.workflows),
    getStep: (id) => byId(daemon.steps, id),
    getPipelineSummary: () => ok(daemon.summary),
    getTaskSubtreeExecutionSummary: () => ok({ total_runs: 0, total_executions: 0, latest_run: null }),
    listProjectNotifications: () => ok({ notifications: [], has_more: false }),
  };
  return {
    ...(await importOriginal<typeof import("../bindings")>()),
    commands: new Proxy({}, { get: (_, name: string) => answers[name] ?? (() => ok([])) }),
    events: new Proxy({}, {
      get: (_, name: string) => ({
        listen: (handler: (event: { payload: unknown }) => void) => {
          const handlers = daemon.handlers.get(name) ?? new Set();
          daemon.handlers.set(name, handlers.add(handler));
          return Promise.resolve(() => handlers.delete(handler));
        },
      }),
    }),
  };
});
vi.mock("./WorkflowAtlas/RunConsole", () => ({ RunConsole: () => null }));

vi.hoisted(() => {
  // The layout worker's own code, run on this thread.
  vi.stubGlobal("Worker", class {
    onmessage: ((event: { data: unknown }) => void) | null = null;
    terminate() { /* nothing to stop */ }
    postMessage({ id, flow }: { id: number; flow: unknown }) {
      void (async () => {
        const { layoutFlowComposite } = await import("./MachineDiagram/flow/composite");
        const layout = await layoutFlowComposite(flow as Parameters<typeof layoutFlowComposite>[0], { cache: false });
        this.onmessage?.({ data: { id, layout } });
      })();
    }
  });
});

const WORKFLOW = createMockWorkflow({ id: "build", name: "Build", kanban_column: "Building", initial_step: "plan" });
const PLAN = createMockStep({ id: "plan", name: "Plan", workflow_id: "build", order: 0 });
const TASK = createMockTask({
  id: "task-1", title: "Original title", level: "ticket",
  workflow_id: "build", current_step_id: "plan", updated_at: "2026-01-01T00:00:00Z",
});
const RETITLED = { ...TASK, title: "Changed title", updated_at: "2026-01-02T00:00:00Z" };

function emit(name: string, payload: object) {
  const handlers = daemon.handlers.get(name);
  if (!handlers?.size) throw new Error(`Nothing listens to ${name}`);
  act(() => {
    for (const handler of [...handlers]) handler({ payload: { scope: testProjectScope, ...payload } });
  });
}

const taskChanged = (change_type: "Created" | "Updated" | "Deleted", task: Task) => {
  emit("taskChangedEvent", {
    task_id: task.id, change_type, task: change_type === "Deleted" ? null : task,
    current_step_id: task.current_step_id, workflow_id: task.workflow_id, level: task.level, archived: false,
  });
};
const stepChanged = (change_type: "Created" | "Updated" | "Deleted", step: Step) => {
  emit("stepChangedEvent", {
    step_id: step.id, workflow_id: step.workflow_id, change_type,
    step: change_type === "Deleted" ? null : step, includes_transitions: false,
  });
};
const workflowCreated = (workflow: Workflow) => {
  emit("workflowChangedEvent", { workflow_id: workflow.id, change_type: "Created", workflow });
};

function Listeners() {
  useTaskChangeListener();
  useWorkflowChangeListener();
  useStepChangeListener();
  usePipelineSummarySync();
  return null;
}

function Pipeline() {
  const setFactoryName = useUIStore((state) => state.setFactoryName);
  useEffect(() => { setFactoryName(NO_FACTORY_SCOPE); }, [setFactoryName]);
  return <WorkflowAtlas />;
}

function show(surface: React.ReactNode) {
  return render(<><Listeners />{surface}</>);
}

beforeEach(() => {
  vi.spyOn(console, "debug").mockImplementation(() => undefined);
  daemon.handlers.clear();
  daemon.tasks = [];
  daemon.workflows = [WORKFLOW];
  daemon.steps = [PLAN];
  daemon.summary = {
    workflows: [makePipelineWorkflow("build", [makePipelineStep("plan", "build", 0, { name: "Plan" })], { name: "Build" })],
  };
});

describe("task events", () => {
  it.each([
    { surface: "list", view: <TasksPage />, ready: () => screen.findByText("Another task") },
    {
      surface: "board", view: <KanbanBoard factoryName={NO_FACTORY_SCOPE} />,
      ready: () => screen.findByRole("region", { name: /Building column, 1 task/ }),
    },
  ])("show a created, retitled and deleted task on the $surface", async ({ view, ready }) => {
    daemon.tasks = [createMockTask({ id: "other", title: "Another task", workflow_id: "build", current_step_id: "plan" })];
    show(view);
    await ready();

    taskChanged("Created", TASK);
    expect(await screen.findByText("Original title")).toBeInTheDocument();

    taskChanged("Updated", RETITLED);
    expect(await screen.findByText("Changed title")).toBeInTheDocument();
    expect(screen.queryByText("Original title")).not.toBeInTheDocument();

    taskChanged("Deleted", RETITLED);
    await waitFor(() => { expect(screen.queryByText("Changed title")).not.toBeInTheDocument(); });
    expect(screen.getByText("Another task")).toBeInTheDocument();
  });

  it("count a task on its pipeline step until it is deleted, through a title edit", async () => {
    show(<Pipeline />);
    // Testing Library finds only the titles directly under an svg element.
    const count = () => [...document.querySelectorAll("svg title")].find((title) => title.textContent === "1 task(s)") ?? null;
    await screen.findByTestId("step-node-Plan");
    expect(count()).toBeNull();

    taskChanged("Created", TASK);
    await waitFor(() => { expect(count()).not.toBeNull(); });

    taskChanged("Updated", RETITLED);
    expect(count()).not.toBeNull();

    taskChanged("Deleted", RETITLED);
    await waitFor(() => { expect(count()).toBeNull(); });
  });

  it("retitle the open task panel", async () => {
    daemon.tasks = [TASK];
    useUIStore.getState().openTask(TASK.id);
    show(<GlobalEntityPanelHost />);
    const panel = await screen.findByTestId("task-detail-panel");
    expect(await within(panel).findByText("Original title")).toBeInTheDocument();

    taskChanged("Updated", RETITLED);
    expect(await within(panel).findByText("Changed title")).toBeInTheDocument();
    expect(within(panel).queryByText("Original title")).not.toBeInTheDocument();
  });
});

describe("workflow and step events", () => {
  const REVIEW = createMockStep({ id: "review", name: "Review", workflow_id: "build", order: 1 });

  it("add an empty column to the board for a created workflow", async () => {
    show(<KanbanBoard factoryName={NO_FACTORY_SCOPE} />);
    await screen.findByRole("region", { name: /Building column/ });

    workflowCreated(createMockWorkflow({ id: "ship", name: "Ship", kanban_column: "Shipping" }));
    expect(await screen.findByRole("region", { name: /Shipping column, 0 tasks/ })).toBeInTheDocument();
  });

  it("draw a created workflow and then its created step on the pipeline", async () => {
    show(<Pipeline />);
    await screen.findByTestId("workflow-region-Build");

    workflowCreated(createMockWorkflow({ id: "ship", name: "Ship" }));
    expect(await screen.findByTestId("workflow-region-Ship")).toBeInTheDocument();

    stepChanged("Created", createMockStep({ id: "deploy", name: "Deploy", workflow_id: "ship" }));
    expect(await screen.findByTestId("step-node-Deploy")).toBeInTheDocument();
  });

  it("add, rename and remove a step in the open workflow panel", async () => {
    useUIStore.getState().openWorkflow("build");
    show(<GlobalEntityPanelHost />);
    const names = () => screen.getAllByTestId("workflow-step-name").map((name) => name.textContent);
    await screen.findByTestId("workflow-panel");
    expect(names()).toEqual(["Plan"]);

    stepChanged("Created", REVIEW);
    await waitFor(() => { expect(names()).toEqual(["Plan", "Review"]); });

    stepChanged("Updated", { ...REVIEW, name: "Approve" });
    await waitFor(() => { expect(names()).toEqual(["Plan", "Approve"]); });

    stepChanged("Deleted", REVIEW);
    await waitFor(() => { expect(names()).toEqual(["Plan"]); });
  });

  it("rename the open step panel", async () => {
    useUIStore.getState().openStep("plan", "build");
    show(<GlobalEntityPanelHost />);
    const panel = await screen.findByTestId("global-entity-panel");
    await within(panel).findByTestId("step-detail-id");
    expect(within(panel).getByText("Plan")).toBeInTheDocument();

    stepChanged("Updated", { ...PLAN, name: "Design" });
    expect(await within(panel).findByText("Design")).toBeInTheDocument();
    expect(within(panel).queryByText("Plan")).not.toBeInTheDocument();
  });
});
