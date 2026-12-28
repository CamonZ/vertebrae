import { beforeEach, describe, expect, it, vi } from "vitest";
import type { CreateStepOptions, PipelineWorkflow, Step, UpdateStepOptions, UpdateWorkflowOptions } from "../bindings";
import { useUIStore } from "../stores/uiStore";
import { chooseDropdownValue } from "../test/dropdown";
import { makePipelineStep, makePipelineWorkflow } from "../test/pipelineFixtures";
import { createMockStep, fireEvent, render, screen, waitFor, within } from "../test/test-utils";
import { GlobalEntityPanelHost } from "./GlobalEntityPanelHost";
import { WorkflowAtlas } from "./WorkflowAtlas";

/**
 * Edits made in the workflow and step panels, shown once they are saved. The
 * daemon boundary is a small store: commands write to it and the panels read it
 * back, so a panel that skips the write or the re-read keeps the old value.
 */
const daemon = vi.hoisted(() => ({
  workflows: [] as PipelineWorkflow[],
  steps: [] as Step[],
}));

vi.mock("../bindings", async (importOriginal) => {
  const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
  const edit = (id: string, change: (workflow: PipelineWorkflow) => Partial<PipelineWorkflow>) => {
    daemon.workflows = daemon.workflows.map((workflow) => (workflow.id === id ? { ...workflow, ...change(workflow) } : workflow));
    return ok(null);
  };
  const answers: Partial<Record<string, (...args: never[]) => unknown>> = {
    getPipelineSummary: () => ok({ workflows: daemon.workflows }),
    getStep: (id: string) => ok(daemon.steps.find((step) => step.id === id)),
    getSharedSettings: () => ok({ acp_providers: [], providers: [] }),
    updateWorkflow: (_scope: unknown, { workflow_id, factory_name, clear_factory_name }: UpdateWorkflowOptions) =>
      edit(workflow_id, (workflow) => ({ factory_name: clear_factory_name ? null : (factory_name ?? workflow.factory_name) })),
    createWorkflowTransition: (_scope: unknown, from: string, to: string) =>
      edit(from, ({ transitions }) => ({
        transitions: [...transitions, { id: `${from}-${to}`, from_workflow_id: from, to_workflow_id: to, target_step_id: null, label: "" }],
      })),
    deleteWorkflowTransition: (_scope: unknown, from: string, to: string) =>
      edit(from, ({ transitions }) => ({ transitions: transitions.filter((route) => route.to_workflow_id !== to) })),
    createStep: ({ workflow_id, name, order, harness }: CreateStepOptions) => {
      const step = createMockStep({ id: "created", name, workflow_id, order, harness: harness ?? null });
      daemon.steps = [...daemon.steps, step];
      void edit(workflow_id, ({ workflow_steps }) => ({
        workflow_steps: [...workflow_steps, makePipelineStep("created", workflow_id, order, { name })],
      }));
      return ok(step);
    },
    updateStep: ({ step_id, harness }: UpdateStepOptions) => {
      daemon.steps = daemon.steps.map((step) => (step.id === step_id ? { ...step, harness: harness ?? step.harness ?? null } : step));
      return ok(null);
    },
  };
  return {
    ...(await importOriginal<typeof import("../bindings")>()),
    commands: new Proxy({}, { get: (_, name: string) => answers[name] ?? (() => ok([])) }),
  };
});
vi.mock("./WorkflowAtlas/RunConsole", () => ({ RunConsole: () => null }));

vi.stubGlobal("Worker", class {
  postMessage() { /* the canvas is not under test */ }
  addEventListener() { /* it never answers */ }
  removeEventListener() { /* it never answers */ }
  terminate() { /* nothing to stop */ }
});

beforeEach(() => {
  useUIStore.getState().setFactoryName(null);
  daemon.steps = [];
  daemon.workflows = [
    makePipelineWorkflow("build", [], { name: "Build", factory_name: "Shared Factory" }),
    makePipelineWorkflow("deploy", [], { name: "Deploy", factory_name: "Shared Factory" }),
  ];
});

const openBuild = async () => {
  useUIStore.getState().openWorkflow("build");
  return screen.findByTestId("workflow-panel");
};

describe("saved workflow edits", () => {
  it("show the factory, then move the page to No Factory once it is cleared", async () => {
    render(<><WorkflowAtlas /><GlobalEntityPanelHost /></>);
    fireEvent.click(within(await screen.findByTestId("factory-card-Shared Factory")).getByText("Shared Factory"));
    const panel = await openBuild();
    const factory = () => within(within(panel).getByTestId("workflow-properties")).getByTitle("Edit factory");
    expect(factory()).toHaveTextContent("Shared Factory");

    fireEvent.click(factory());
    fireEvent.change(within(panel).getByLabelText("Factory"), { target: { value: "" } });
    fireEvent.keyDown(within(panel).getByLabelText("Factory"), { key: "Enter" });

    await waitFor(() => { expect(factory()).toHaveTextContent("No factory"); });
    expect(await screen.findByText("No Factory", { selector: "h1" })).toBeInTheDocument();
  });

  it("list an added route and drop it once removed", async () => {
    render(<GlobalEntityPanelHost />);
    await openBuild();
    expect(screen.queryByTestId("workflow-route-out")).not.toBeInTheDocument();

    fireEvent.click(screen.getByTestId("workflow-add-route"));
    fireEvent.click(screen.getByTestId("workflow-route-option-deploy"));
    expect(await screen.findByTestId("workflow-route-out")).toHaveTextContent("Deploy");
    expect(screen.queryByTestId("workflow-add-route")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Remove route to Deploy" }));
    await waitFor(() => { expect(screen.queryByTestId("workflow-route-out")).not.toBeInTheDocument(); });
    expect(screen.getByTestId("workflow-add-route")).toBeInTheDocument();
  });

  it("show the harness of the provider picked for a new step and for a saved one", async () => {
    render(<GlobalEntityPanelHost />);
    await openBuild();

    fireEvent.click(screen.getByTestId("workflow-add-step"));
    fireEvent.change(await screen.findByLabelText("Step name"), { target: { value: "Implement" } });
    chooseDropdownValue(screen.getByTestId("step-provider-select"), "openai");
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));

    fireEvent.click(await screen.findByText("Implement", { selector: "[data-testid=workflow-step-name]" }));
    await waitFor(() => { expect(screen.getByTestId("step-harness-value")).toHaveTextContent("Codex"); });

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    chooseDropdownValue(screen.getByTestId("step-provider-select"), "anthropic");
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await waitFor(() => { expect(screen.getByTestId("step-harness-value")).toHaveTextContent("Claude"); });
  });
});
