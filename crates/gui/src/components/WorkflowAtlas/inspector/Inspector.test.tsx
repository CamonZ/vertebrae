import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  type PipelineStep,
  type PipelineSummary,
  type PipelineWorkflow,
  type Step,
  type StepHarness,
} from "../../../bindings";
import { useStep, useSteps } from "../../../hooks";
import { createMockAgentConfig, testProjectScope } from "../../../test/test-utils";
import { buildAtlasModel } from "../adapter/buildAtlasModel";
import { StepInspector } from "./StepInspector";
import { WorkflowInspector } from "./WorkflowInspector";

vi.mock("../../shared/PanelCode", () => ({
  PanelCode: ({
    source,
    language,
    label,
    onChange,
    error,
  }: import("../../shared/PanelCode").PanelCodeProps) =>
    onChange ? (
      <textarea
        aria-label={label}
        value={source}
        onChange={(e) => { onChange(e.target.value); }}
        aria-invalid={Boolean(error)}
        aria-describedby={error ? "step-editor-error" : undefined}
      />
    ) : (
      <pre data-language={language}>{source}</pre>
    ),
}));

const mocks = vi.hoisted(() => ({
  createStep: vi.fn(),
  getSharedSettings: vi.fn().mockResolvedValue({ status: "ok", data: { acp_providers: [] } }),
  updateStep: vi.fn(),
  deleteStep: vi.fn(),
  updateWorkflow: vi.fn(),
}));

vi.mock("../../../hooks", () => ({ useStep: vi.fn(), useSteps: vi.fn() }));
vi.mock("../../../bindings", () => ({ commands: mocks }));

const makeStep = (id: string, workflowId: string, order: number, overrides: Partial<PipelineStep> = {}): PipelineStep => ({
  id, name: id, workflow_id: workflowId, goal: null, step_order: order, step_type: "llm_inference",
  transitions_to: [], transition_sessions: {}, task_counts: { epic: 0, ticket: 0, task: 0 },
  pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 }, active_count: 0, ...overrides,
});

const makeWorkflow = (id: string, steps: PipelineStep[], overrides: Partial<PipelineWorkflow> = {}): PipelineWorkflow => ({
  id, name: id, description: null, initial_step_id: steps[0]?.id ?? null, kanban_column: null,
  factory_name: null, is_default: false, display_order: 0, workflow_steps: steps, transitions: [], ...overrides,
});

const SUMMARY: PipelineSummary = {
  workflows: [
    makeWorkflow("wf-build", [
      makeStep("s1", "wf-build", 0, { name: "Plan", pipeline_counts: { epic: 0, ticket: 1, task: 2, active: 1 } }),
      makeStep("s2", "wf-build", 1, { name: "Execute", transitions_to: ["s1"] }),
      makeStep("s3", "wf-build", 2, { name: "Review", step_type: "human_input" }),
      makeStep("s4", "wf-build", 3, { name: "Done", step_type: "finish" }),
    ], {
      name: "Build", description: "Compile and verify", kanban_column: "in_progress", is_default: true,
      factory_name: "Delivery",
      transitions: [{ id: "t1", from_workflow_id: "wf-build", to_workflow_id: "wf-deploy", target_step_id: "d1", label: "green" }],
    }),
    makeWorkflow("wf-deploy", [makeStep("d1", "wf-deploy", 0, { name: "Ship", step_type: "finish" })], {
      name: "Deploy", kanban_column: "review",
    }),
  ],
};

const MODEL = buildAtlasModel(SUMMARY);

function makeFullStep(overrides: Partial<Step> = {}): Step {
  return {
    id: "s1", name: "Plan", workflow_id: "wf-build", goal: "Draft a plan", step_order: 0,
    step_type: "llm_inference", harness: null, transitions_to: ["s2"],
    config: {
      prompt: "Plan {{ task.title }}", agents: ["architect"], skills: ["planning"],
      agent_config: createMockAgentConfig({ model: "claude-opus" }), output_schema: null,
    },
    persistence_options: null, created_at: "2026-01-01T00:00:00Z", updated_at: "2026-01-01T00:00:00Z",
    ...overrides,
  } as Step;
}

const mockUseStep = (step: Step | null, isLoading = false) => {
  vi.mocked(useStep).mockReturnValue({ step, isLoading, error: null, refetch: vi.fn() } as unknown as ReturnType<typeof useStep>);
};

beforeEach(() => {
  vi.clearAllMocks();
  mockUseStep(null, false);
  vi.mocked(useSteps).mockReturnValue([]);
  mocks.createStep.mockResolvedValue({ status: "ok", data: makeFullStep({ id: "s-new" }) });
  mocks.updateStep.mockResolvedValue({ status: "ok", data: makeFullStep() });
  mocks.deleteStep.mockResolvedValue({ status: "ok", data: null });
  mocks.updateWorkflow.mockResolvedValue({ status: "ok", data: {} as never });
});

describe("WorkflowInspector", () => {
  it("renders workflow details, steps, routes, default badge, and topology navigation", () => {
    const onSelect = vi.fn();
    const onClose = vi.fn();
    const onHoverEdge = vi.fn();
    render(
      <WorkflowInspector model={MODEL} workflowId="wf-build" onSelect={onSelect} onClose={onClose} onHoverEdge={onHoverEdge} />,
    );
    expect(screen.getByText("Build")).toBeInTheDocument();
    expect(screen.getByText("Default")).toBeInTheDocument();
    expect(screen.getByTestId("factory-name-value")).toHaveTextContent("Delivery");
    expect(screen.getByTestId("workflow-detail-id")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /1Plan/ }));
    expect(onSelect).toHaveBeenCalledWith({ type: "step", workflowId: "wf-build", stepId: "s1" });

    const deployRoute = screen.getByRole("button", { name: /Deploy/ });
    fireEvent.mouseEnter(deployRoute);
    expect(onHoverEdge).toHaveBeenCalledWith(expect.any(String));
    fireEvent.mouseLeave(deployRoute);
    expect(onHoverEdge).toHaveBeenCalledWith(null);
    fireEvent.click(deployRoute);
    expect(onSelect).toHaveBeenCalledWith({ type: "workflow", workflowId: "wf-deploy" });

    fireEvent.click(screen.getByRole("button", { name: "Close panel" }));
    expect(onClose).toHaveBeenCalled();
  });

  it("updates factory name and creates steps including structured_inference", async () => {
    const onSelect = vi.fn();
    render(<WorkflowInspector model={MODEL} workflowId="wf-build" onSelect={onSelect} onClose={vi.fn()} />);

    fireEvent.click(screen.getByTestId("factory-name-edit"));
    fireEvent.change(screen.getByLabelText("Factory name"), { target: { value: "Release" } });
    fireEvent.click(screen.getByTestId("factory-name-save"));
    await waitFor(() => {
      expect(mocks.updateWorkflow).toHaveBeenCalledWith(
        testProjectScope,
        expect.objectContaining({ workflow_id: "wf-build", factory_name: "Release", clear_factory_name: false }),
      );
    });

    fireEvent.click(screen.getByRole("button", { name: "Add step" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Classify" } });
    fireEvent.change(screen.getByLabelText("Type"), { target: { value: "structured_inference" } });
    fireEvent.change(screen.getByLabelText("Provider"), { target: { value: "anthropic" } });
    fireEvent.change(screen.getByLabelText("Model"), { target: { value: "claude-sonnet" } });
    fireEvent.change(screen.getByLabelText("State"), { target: { value: "{{ task.title }}" } });
    fireEvent.change(screen.getByLabelText("Questions"), { target: { value: '{"ok":{"question":"Ready?","type":"boolean"}}' } });
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));
    await waitFor(() => {
      expect(mocks.createStep).toHaveBeenCalledWith(
        expect.objectContaining({ workflow_id: "wf-build", name: "Classify", step_type: "structured_inference" }),
        testProjectScope,
      );
    });
    expect(onSelect).toHaveBeenCalledWith({ type: "step", workflowId: "wf-build", stepId: "s-new" });
  });
});

describe("StepInspector", () => {
  it("renders inference config, harness default, transitions, and schema tree", () => {
    const onSelect = vi.fn();
    mockUseStep(makeFullStep({
      config: {
        prompt: "Plan {{ task.title }}", agents: ["architect"], skills: ["planning"],
        agent_config: createMockAgentConfig({ model: "claude-opus" }),
        output_schema: { type: "object", properties: { summary: { type: "string" } } },
      },
    }));
    render(<StepInspector model={MODEL} workflowId="wf-build" stepId="s1" onSelect={onSelect} onClose={vi.fn()} />);
    expect(screen.getByText("Draft a plan")).toBeInTheDocument();
    expect(screen.getByTestId("step-harness-value")).toHaveTextContent("Sacrum default");
    expect(screen.getByText("architect")).toBeInTheDocument();
    expect(screen.getByText("planning")).toBeInTheDocument();
    expect(screen.getByText("claude-opus")).toBeInTheDocument();
    expect(screen.getByText("summary")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Execute/ }));
    expect(onSelect).toHaveBeenCalledWith({ type: "step", workflowId: "wf-build", stepId: "s2" });
  });

  it("edits inference step, preserves unchanged transitions, validates persistence, and drops incompatible reasoning effort", async () => {
    mockUseStep(makeFullStep({ harness: "claude" as StepHarness }));
    render(<StepInspector model={MODEL} workflowId="wf-build" stepId="s1" onSelect={vi.fn()} onClose={vi.fn()} />);

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByLabelText("Name"), { target: { value: "Plan v2" } });
    fireEvent.change(screen.getByLabelText("Step harness"), { target: { value: "typesafe" } });
    expect(screen.queryByLabelText("Reasoning effort")).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Persistence options"), { target: { value: "{bad" } });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    expect(screen.getByText("Persistence options must be valid JSON.")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Persistence options"), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await waitFor(() => {
      expect(mocks.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({ step_id: "s1", name: "Plan v2", transitions_to: null, harness: "typesafe" }),
        testProjectScope,
      );
    });
  });

  it("renders route decisions, conversation session directives, and unconfigured route state", () => {
    const routeModel = buildAtlasModel({
      workflows: [makeWorkflow("wf-r", [
        makeStep("r1", "wf-r", 0, { name: "Decide", step_type: "route", transitions_to: ["a1"] }),
        makeStep("a1", "wf-r", 1, { name: "Agent", step_type: "llm_inference" }),
      ])],
    });
    const routeStep = makeFullStep({
      id: "r1", workflow_id: "wf-r", name: "Decide", step_type: "route",
      config: {
        route_config: {
          rules: [{ id: "retry", transition: { type: "intra_workflow", step_id: "a1" }, session: { mode: "resume" } }],
          default: { transition: { type: "intra_workflow", step_id: "a1" } },
        },
      },
    });
    mockUseStep(routeStep);
    const { rerender } = render(
      <StepInspector model={routeModel} workflowId="wf-r" stepId="r1" onSelect={vi.fn()} onClose={vi.fn()} />,
    );
    expect(screen.getByTestId("route-decisions-section")).toBeInTheDocument();
    expect(screen.getAllByTestId("route-decision")).toHaveLength(2);

    mockUseStep(makeFullStep({ id: "r1", workflow_id: "wf-r", step_type: "route", config: { route_config: null } }));
    rerender(<StepInspector model={routeModel} workflowId="wf-r" stepId="r1" onSelect={vi.fn()} onClose={vi.fn()} />);
    expect(screen.getByTestId("route-config-unconfigured")).toBeInTheDocument();

    mockUseStep(makeFullStep({ id: "a1", workflow_id: "wf-r", name: "Agent", step_type: "llm_inference" }));
    vi.mocked(useSteps).mockReturnValue([routeStep]);
    rerender(<StepInspector model={routeModel} workflowId="wf-r" stepId="a1" onSelect={vi.fn()} onClose={vi.fn()} />);
    expect(screen.getByTestId("step-conversation-section")).toHaveTextContent("Decide · retry");
  });

  it("renders execute script and validates required output schema on save", async () => {
    const execModel = buildAtlasModel({
      workflows: [makeWorkflow("wf-e", [makeStep("e1", "wf-e", 0, { name: "Run", step_type: "execute" })])],
    });
    mockUseStep(makeFullStep({
      id: "e1", workflow_id: "wf-e", name: "Run", step_type: "execute",
      config: { version: 1, script: "let x = 1;", context: null, output_schema: { type: "object" } },
    }));
    render(<StepInspector model={execModel} workflowId="wf-e" stepId="e1" onSelect={vi.fn()} onClose={vi.fn()} />);
    expect(screen.getByTestId("execute-script-section")).toBeInTheDocument();
    expect(screen.queryByTestId("step-harness-section")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByLabelText("Output schema"), { target: { value: "" } });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    expect(screen.getByText("Execute steps require a valid output schema.")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Output schema"), { target: { value: '{"type":"object"}' } });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await waitFor(() => {
      expect(mocks.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({ step_id: "e1", harness: null }),
        testProjectScope,
      );
    });
  });

  it("renders stop boundary continuation and resets draft on step change", () => {
    const stopModel = buildAtlasModel({
      workflows: [makeWorkflow("wf-s", [
        makeStep("st1", "wf-s", 0, { name: "Pause", step_type: "stop", transitions_to: ["st2"] }),
        makeStep("st2", "wf-s", 1, { name: "Resume", step_type: "finish" }),
      ])],
    });
    mockUseStep(makeFullStep({ id: "st1", workflow_id: "wf-s", name: "Pause", step_type: "stop", transitions_to: ["st2"], config: null }));
    const { rerender } = render(
      <StepInspector model={stopModel} workflowId="wf-s" stepId="st1" onSelect={vi.fn()} onClose={vi.fn()} />,
    );
    expect(screen.getByText(/run boundary is not dispatched/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Resume/ })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.getByTestId("step-editor")).toBeInTheDocument();
    rerender(<StepInspector model={stopModel} workflowId="wf-s" stepId="st2" onSelect={vi.fn()} onClose={vi.fn()} />);
    expect(screen.queryByTestId("step-editor")).not.toBeInTheDocument();
  });
});
