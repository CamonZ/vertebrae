import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PipelineWorkflow } from "../../bindings";
import { SELECTED_PROJECT_TARGET } from "../../query/projectTarget";
import { useUIStore } from "../../stores/uiStore";
import { makePipelineStep as makeStep, makePipelineWorkflow as makeWorkflow } from "../../test/pipelineFixtures";
import { fireEvent, render, screen, testProjectScope, waitFor, within } from "../../test/test-utils";
import { WorkflowPanel } from "./WorkflowPanel";

const mocks = vi.hoisted(() => ({
  updateWorkflow: vi.fn(),
  deleteWorkflow: vi.fn(),
  getWorkflowWithTasks: vi.fn(),
  updateStep: vi.fn(),
  deleteStep: vi.fn(),
  createWorkflowTransition: vi.fn(),
  deleteWorkflowTransition: vi.fn(),
}));

vi.mock("../../bindings", () => ({ commands: mocks }));
vi.mock("../../hooks/useStep", () => ({ useSteps: () => [] }));

const ok = <T,>(data: T) => ({ status: "ok", data });

const BUILD = makeWorkflow("wf-build", [
  makeStep("s1", "wf-build", 10, { name: "Plan" }),
  makeStep("s2", "wf-build", 20, { name: "Execute" }),
  makeStep("s3", "wf-build", 30, { name: "Done", step_type: "finish" }),
], {
  name: "Build",
  factory_name: "Delivery",
  transitions: [{ id: "t1", from_workflow_id: "wf-build", to_workflow_id: "wf-deploy", target_step_id: "d1", label: "green" }],
});

const WORKFLOWS: PipelineWorkflow[] = [
  BUILD,
  makeWorkflow("wf-deploy", [makeStep("d1", "wf-deploy", 0, { name: "Ship", step_type: "finish" })], { name: "Deploy" }),
  makeWorkflow("wf-audit", [], { name: "Audit" }),
];

function renderPanel(onClose = vi.fn(), onHoverEdge = vi.fn()) {
  render(
    <WorkflowPanel
      workflow={BUILD}
      workflows={WORKFLOWS}
      target={SELECTED_PROJECT_TARGET}
      onClose={onClose}
      onHoverEdge={onHoverEdge}
    />,
  );

  return { onClose, onHoverEdge };
}

beforeEach(() => {
  vi.clearAllMocks();
  mocks.updateWorkflow.mockResolvedValue(ok({}));
  mocks.deleteWorkflow.mockResolvedValue(ok(null));
  mocks.getWorkflowWithTasks.mockResolvedValue(ok({ tasks: [{ id: "a" }, { id: "b" }] }));
  mocks.updateStep.mockResolvedValue(ok({}));
  mocks.deleteStep.mockResolvedValue(ok(null));
  mocks.createWorkflowTransition.mockResolvedValue(ok({}));
  mocks.deleteWorkflowTransition.mockResolvedValue(ok(null));
});

describe("WorkflowPanel", () => {
  it("lists steps in order and opens steps and routed workflows", () => {
    const openStep = vi.spyOn(useUIStore.getState(), "openStep");
    const openWorkflow = vi.spyOn(useUIStore.getState(), "openWorkflow");
    const { onHoverEdge } = renderPanel();

    const rows = screen.getAllByTestId("workflow-step-row");
    expect(rows.map((row) => row.textContent)).toEqual([
      expect.stringMatching(/1.*Plan/),
      expect.stringMatching(/2.*Execute/),
      expect.stringMatching(/3.*Done/),
    ]);

    fireEvent.click(screen.getByText("Execute"));
    expect(openStep).toHaveBeenCalledWith("s2", "wf-build", SELECTED_PROJECT_TARGET);

    const route = screen.getByTestId("workflow-route-out");
    fireEvent.mouseEnter(route);
    expect(onHoverEdge).toHaveBeenCalledWith("X_t1");
    fireEvent.click(within(route).getByText("Deploy"));
    expect(openWorkflow).toHaveBeenCalledWith("wf-deploy", SELECTED_PROJECT_TARGET);
  });

  it("clears an emptied optional field instead of saving a blank value", async () => {
    renderPanel();

    fireEvent.click(screen.getByTitle("Edit factory"));
    fireEvent.change(screen.getByLabelText("Factory"), { target: { value: "  " } });
    fireEvent.keyDown(screen.getByLabelText("Factory"), { key: "Enter" });

    await waitFor(() => {
      expect(mocks.updateWorkflow).toHaveBeenCalledWith(
        testProjectScope,
        expect.objectContaining({ workflow_id: "wf-build", factory_name: null, clear_factory_name: true }),
      );
    });
  });

  it("reorders steps from the keyboard by writing only the moved orders", async () => {
    renderPanel();

    fireEvent.keyDown(screen.getByRole("button", { name: "Move Plan" }), { key: "ArrowDown", altKey: true });

    await waitFor(() => { expect(mocks.updateStep).toHaveBeenCalledTimes(2); });
    expect(mocks.updateStep.mock.calls.map(([update]) => update as { step_id: string; order: number })).toEqual(
      expect.arrayContaining([
        expect.objectContaining({ step_id: "s2", order: 10 }),
        expect.objectContaining({ step_id: "s1", order: 20 }),
      ]),
    );
  });

  it("opens the step draft panel for this workflow from Add step", () => {
    renderPanel();

    fireEvent.click(screen.getByTestId("workflow-add-step"));

    expect(useUIStore.getState().project.selection).toEqual({ type: "step_draft", workflowId: "wf-build", target: SELECTED_PROJECT_TARGET });
  });

  it("removes a step only after confirming", async () => {
    renderPanel();

    fireEvent.click(screen.getByRole("button", { name: "Remove Execute" }));
    expect(mocks.deleteStep).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Remove step" }));

    await waitFor(() => { expect(mocks.deleteStep).toHaveBeenCalledWith("s2", testProjectScope); });
  });

  it("offers routes only to workflows not already targeted and removes existing routes", async () => {
    renderPanel();

    fireEvent.click(screen.getByTestId("workflow-add-route"));
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual(["Audit"]);
    fireEvent.click(screen.getByTestId("workflow-route-option-wf-audit"));
    await waitFor(() => {
      expect(mocks.createWorkflowTransition).toHaveBeenCalledWith(testProjectScope, "wf-build", "wf-audit", null, null);
    });

    fireEvent.click(screen.getByRole("button", { name: "Remove route to Deploy" }));
    await waitFor(() => {
      expect(mocks.deleteWorkflowTransition).toHaveBeenCalledWith(testProjectScope, "wf-build", "wf-deploy");
    });
  });

  it("shows the assigned task count and blocks deleting a workflow that still has tasks", async () => {
    renderPanel();

    fireEvent.click(screen.getByTestId("workflow-more-actions"));
    fireEvent.click(screen.getByTestId("workflow-delete"));

    await waitFor(() => {
      expect(screen.getByTestId("workflow-delete-task-count")).toHaveTextContent("2 tasks are assigned to this workflow. Move them");
    });
    const confirm = within(screen.getByTestId("workflow-delete-confirmation")).getByRole("button", { name: /Delete/ });
    expect(confirm).toBeDisabled();
    fireEvent.click(confirm);
    expect(mocks.deleteWorkflow).not.toHaveBeenCalled();
  });

  it("deletes a workflow without tasks after confirming", async () => {
    mocks.getWorkflowWithTasks.mockResolvedValue(ok({ tasks: [] }));
    const { onClose } = renderPanel();

    fireEvent.click(screen.getByTestId("workflow-more-actions"));
    fireEvent.click(screen.getByTestId("workflow-delete"));

    await waitFor(() => {
      expect(screen.getByTestId("workflow-delete-task-count")).toHaveTextContent("No tasks are assigned to this workflow.");
    });
    expect(mocks.deleteWorkflow).not.toHaveBeenCalled();

    fireEvent.click(within(screen.getByTestId("workflow-delete-confirmation")).getByRole("button", { name: /Delete/ }));
    await waitFor(() => { expect(mocks.deleteWorkflow).toHaveBeenCalledWith(testProjectScope, "wf-build"); });
    await waitFor(() => { expect(onClose).toHaveBeenCalled(); });
  });
});
