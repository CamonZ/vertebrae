import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PipelineSummary } from "../../bindings";
import { useUIStore } from "../../stores/uiStore";
import { fireEvent, render, screen, waitFor } from "../../test/test-utils";
import { step, workflow } from "./adapter/machineFlow.fixture";
import { WorkflowAtlas } from "./WorkflowAtlas";

vi.mock("./RunConsole", () => ({ RunConsole: () => null }));
vi.mock("../KanbanBoard", () => ({
  KanbanBoard: ({ factoryName }: { factoryName: unknown }) => (
    <div data-testid="kanban-board-stub">{typeof factoryName === "string" ? factoryName : "none"}</div>
  ),
}));

const mockSummary = vi.fn<() => { summary: PipelineSummary | null; isLoading: boolean; error: string | null }>();
vi.mock("../../hooks/usePipelineSummary", () => ({
  usePipelineSummary: () => mockSummary(),
}));

const workerSpy = vi.hoisted(() => {
  const requests: unknown[] = [];
  class MockWorker {
    onmessage: ((e: { data: unknown }) => void) | null = null;
    onerror: ((e: unknown) => void) | null = null;
    terminate() { /* noop */ }
    postMessage(req: { id: number; flow: unknown; composite?: boolean }) {
      requests.push(req);
      void (async () => {
        const { layoutFlow } = await import("../MachineDiagram/flow/layout");
        const { layoutFlowComposite } = await import("../MachineDiagram/flow/composite");
        const layout = await (req.composite ? layoutFlowComposite : layoutFlow)(
          req.flow as Parameters<typeof layoutFlow>[0],
        );
        this.onmessage?.({ data: { id: req.id, layout } });
      })();
    }
  }
  vi.stubGlobal("Worker", MockWorker);
  return { requests };
});

function makeFactorySummary(): PipelineSummary {
  const a = { ...workflow("a", [step("plan", "llm_inference", 0), step("done", "finish", 1)]), name: "Alpha", factory_name: "Delivery" };
  const b = { ...workflow("b", [step("ship", "finish", 0)]), name: "Beta", factory_name: "Delivery" };
  a.transitions = [{ id: "ab", from_workflow_id: "a", to_workflow_id: "b", target_step_id: "ship", label: "next" }];
  return { workflows: [a, b] };
}

beforeEach(() => {
  workerSpy.requests.length = 0;
  useUIStore.getState().resetPanelLayout();
  useUIStore.getState().resetEntityPanel();
  useUIStore.getState().setFactoryName(null);
  vi.mocked(invoke).mockResolvedValue(null);
  mockSummary.mockReturnValue({ summary: makeFactorySummary(), isLoading: false, error: null });
});

describe("WorkflowAtlas machine integration", () => {
  it("starts no layout worker on the factories page and lays out once a factory opens", async () => {
    render(<WorkflowAtlas />);
    expect(screen.getByTestId("factories-page")).toBeInTheDocument();
    expect(workerSpy.requests).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: /Delivery/ }));
    await waitFor(() => {
      expect(screen.getByTestId("workflow-station-Alpha")).toBeInTheDocument();
      expect(screen.getByTestId("workflow-station-Beta")).toBeInTheDocument();
    });
    expect(workerSpy.requests.length).toBeGreaterThan(0);
  });

  it("lists workflows and steps, expands steps on click, and retains per-scope search", async () => {
    render(<WorkflowAtlas />);
    const rootSearch = screen.getByPlaceholderText("Find a factory or workflow…");
    fireEvent.change(rootSearch, { target: { value: "Del" } });

    fireEvent.click(screen.getByRole("button", { name: /Delivery/ }));
    await waitFor(() => { expect(screen.getByTestId("workflow-station-Alpha")).toBeInTheDocument(); });

    const flowSearch = screen.getByPlaceholderText("Find a step or workflow…");
    expect(flowSearch).toHaveValue("");
    fireEvent.change(flowSearch, { target: { value: "plan" } });

    fireEvent.click(screen.getByTestId("atlas-step-row-plan"));
    expect(useUIStore.getState().project.selection).toMatchObject({ type: "step", workflowId: "a", stepId: "plan" });

    fireEvent.click(screen.getByRole("button", { name: "Factories" }));
    expect(screen.getByPlaceholderText("Find a factory or workflow…")).toHaveValue("Del");
  });

  it("retires a removed factory back to the factories page", async () => {
    useUIStore.getState().setFactoryName("Delivery");
    const { rerender } = render(<WorkflowAtlas />);
    await waitFor(() => { expect(screen.getByTestId("atlas-graph")).toBeInTheDocument(); });

    mockSummary.mockReturnValue({ summary: { workflows: [] }, isLoading: false, error: null });
    rerender(<WorkflowAtlas />);
    await waitFor(() => { expect(screen.getByText("No workflows configured")).toBeInTheDocument(); });
  });
});
