import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PipelineStep, PipelineSummary, PipelineWorkflow } from "../../bindings";
import { useUIStore } from "../../stores/uiStore";
import { fireEvent, render, screen, waitFor, within } from "../../test/test-utils";
import { WorkflowAtlas } from "./WorkflowAtlas";

vi.mock("./RunConsole", () => ({ RunConsole: () => null }));
vi.mock("../KanbanBoard", () => ({
  KanbanBoard: ({ factoryName }: { factoryName: unknown }) => (
    <div data-testid="kanban-board-stub">
      {typeof factoryName === "string" ? factoryName : "no-factory"}
    </div>
  ),
}));

const mockSummary = vi.fn<() => { summary: PipelineSummary | null; isLoading: boolean; error: string | null }>();
vi.mock("../../hooks/usePipelineSummary", () => ({
  usePipelineSummary: () => mockSummary(),
}));

const mkStep = (id: string, workflowId: string, order: number, overrides: Partial<PipelineStep> = {}): PipelineStep => ({
  id, name: id, workflow_id: workflowId, goal: null, step_order: order, step_type: "llm_inference",
  transitions_to: [], transition_sessions: {}, task_counts: { epic: 0, ticket: 0, task: 0 },
  pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 }, active_count: 0, ...overrides,
});

const mkWf = (id: string, steps: PipelineStep[], overrides: Partial<PipelineWorkflow> = {}): PipelineWorkflow => ({
  id, name: id, description: null, initial_step_id: steps[0]?.id ?? null, kanban_column: null,
  factory_name: null, is_default: false, display_order: 0, workflow_steps: steps, transitions: [], ...overrides,
});

const SUMMARY: PipelineSummary = {
  workflows: [
    mkWf("wf-a", [mkStep("a1", "wf-a", 0, { name: "Plan" }), mkStep("a2", "wf-a", 1, { name: "Done", step_type: "finish" })], {
      name: "Build", factory_name: "Factory A",
      transitions: [{ id: "t1", from_workflow_id: "wf-a", to_workflow_id: "wf-b", target_step_id: "b1", label: "ship" }],
    }),
    mkWf("wf-b", [mkStep("b1", "wf-b", 0, { name: "Deploy", step_type: "finish" })], {
      name: "Release", factory_name: "Factory B",
    }),
    mkWf("wf-u", [mkStep("u1", "wf-u", 0, { name: "Adhoc" })], { name: "Standalone", factory_name: null }),
  ],
};

beforeEach(() => {
  useUIStore.getState().resetPanelLayout();
  useUIStore.getState().resetEntityPanel();
  useUIStore.getState().setFactoryName(null);
  vi.mocked(invoke).mockResolvedValue(null);
  mockSummary.mockReturnValue({ summary: SUMMARY, isLoading: false, error: null });
});

describe("WorkflowAtlas", () => {
  it("shows loading and empty states", () => {
    mockSummary.mockReturnValue({ summary: null, isLoading: true, error: null });
    const { rerender } = render(<WorkflowAtlas />);
    expect(screen.getByText("Loading workflows…")).toBeInTheDocument();

    mockSummary.mockReturnValue({ summary: { workflows: [] }, isLoading: false, error: null });
    rerender(<WorkflowAtlas />);
    expect(screen.getByText("No workflows configured")).toBeInTheDocument();
  });

  it("renders factory cards at root, filters by search, and opens a single workflow", async () => {
    render(<WorkflowAtlas />);
    expect(screen.getByTestId("factories-page")).toBeInTheDocument();
    expect(screen.getByTestId("factory-card-Factory A")).toBeInTheDocument();
    expect(screen.getByTestId("factory-card-Factory B")).toBeInTheDocument();
    expect(screen.queryByRole("radiogroup", { name: "Workflow view" })).not.toBeInTheDocument();

    fireEvent.change(screen.getByPlaceholderText("Find a factory or workflow…"), { target: { value: "Release" } });
    expect(screen.queryByTestId("factory-card-Factory A")).not.toBeInTheDocument();
    expect(screen.getByTestId("factory-card-Factory B")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Release" }));
    await waitFor(() => { expect(screen.getByTestId("atlas-graph")).toBeInTheDocument(); });
    expect(screen.getByRole("navigation", { name: "Breadcrumb" })).toHaveTextContent("Release");
  });

  it("opens a factory in Flow view, toggles step expansion, switches to Board, and returns to root", async () => {
    render(<WorkflowAtlas />);
    fireEvent.click(within(screen.getByTestId("factory-card-Factory A")).getByRole("button", { name: /Factory A/ }));

    await waitFor(() => { expect(screen.getByTestId("atlas-graph")).toBeInTheDocument(); });
    expect(screen.getByTestId("atlas-workflow-index")).toBeInTheDocument();
    const buildRow = screen.getByTestId("atlas-workflow-row-Build");
    expect(buildRow).toHaveAttribute("aria-expanded", "false");
    fireEvent.click(buildRow);
    expect(buildRow).toHaveAttribute("aria-expanded", "true");

    fireEvent.click(screen.getByRole("radio", { name: "Board" }));
    expect(screen.getByTestId("kanban-board-stub")).toHaveTextContent("Factory A");

    fireEvent.click(screen.getByRole("radio", { name: "Flow" }));
    await waitFor(() => { expect(screen.getByTestId("atlas-graph")).toBeInTheDocument(); });

    fireEvent.click(screen.getByRole("button", { name: "Factories" }));
    expect(screen.getByTestId("factories-page")).toBeInTheDocument();
  });
});
