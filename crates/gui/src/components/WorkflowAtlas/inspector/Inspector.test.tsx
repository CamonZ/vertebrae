import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PipelineWorkflow, Step, StepHarness } from "../../../bindings";
import { useStep, useSteps } from "../../../hooks";
import { useUIStore } from "../../../stores/uiStore";
import { makePipelineStep as makeStep, makePipelineWorkflow as makeWorkflow } from "../../../test/pipelineFixtures";
import { chooseDropdownValue } from "../../../test/dropdown";
import { createMockAgentConfig, testProjectScope } from "../../../test/test-utils";
import { StepInspector } from "./StepInspector";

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

const WORKFLOWS: PipelineWorkflow[] = [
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
];

function inspect(workflows: PipelineWorkflow[], stepId: string) {
  const workflow = workflows.find((candidate) => candidate.workflow_steps.some((step) => step.id === stepId)) ?? makeWorkflow("missing", []);
  return <StepInspector workflows={workflows} workflow={workflow} stepId={stepId} onClose={vi.fn()} />;
}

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

describe("StepInspector", () => {
  it("renders inference config, harness default, transitions, and schema tree", () => {
    const openStep = vi.spyOn(useUIStore.getState(), "openStep");
    mockUseStep(makeFullStep({
      config: {
        prompt: "Plan {{ task.title }}", agents: ["architect"], skills: ["planning"],
        agent_config: createMockAgentConfig({ model: "claude-opus" }),
        output_schema: { type: "object", properties: { summary: { type: "string" } } },
      },
    }));
    render(inspect(WORKFLOWS, "s1"));
    expect(screen.getByText("Draft a plan")).toBeInTheDocument();
    expect(screen.getByTestId("step-harness-value")).toHaveTextContent("No harness");
    expect(screen.getByText("architect")).toBeInTheDocument();
    expect(screen.getByText("planning")).toBeInTheDocument();
    expect(screen.getByText("claude-opus")).toBeInTheDocument();
    expect(screen.getByText("summary")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Execute/ }));
    expect(openStep).toHaveBeenCalledWith("s2", "wf-build", expect.anything());
  });

  it("edits an inference step in place of its details and takes the harness from the provider", async () => {
    mockUseStep(makeFullStep({ harness: "claude" as StepHarness }));
    render(inspect(WORKFLOWS, "s1"));

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.queryByText("Draft a plan", { selector: ".wfd-text" })).not.toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Step name"), { target: { value: "Plan v2" } });
    fireEvent.change(screen.getByLabelText("System prompt"), { target: { value: "Be terse" } });
    expect(screen.getByTestId("step-provider-select")).toHaveTextContent("Anthropic");
    chooseDropdownValue(screen.getByTestId("step-provider-select"), "openai");
    expect(screen.getByText("Runs on the Codex harness")).toBeInTheDocument();
    expect(screen.getByLabelText("Verbosity")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("switch", { name: "Save output as artifact" }));
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    expect(screen.getByText("Name the artifact")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Artifact name"), { target: { value: "plan" } });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    expect(screen.getByText("Saving needs an output schema")).toBeInTheDocument();
    expect(mocks.updateStep).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("switch", { name: "Save output as artifact" }));
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await waitFor(() => {
      expect(mocks.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({
          step_id: "s1",
          name: "Plan v2",
          transitions_to: null,
          harness: "codex",
          clear_persistence_options: true,
          config: expect.objectContaining({ agent_config: { system_prompt: "Be terse" } }) as unknown,
        }),
        testProjectScope,
      );
    });
  });

  it("picks next steps only from the same workflow and saves the edited list", async () => {
    mockUseStep(makeFullStep({ id: "s2", name: "Execute", transitions_to: ["s1"] }));
    render(inspect(WORKFLOWS, "s2"));

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.click(screen.getByTestId("step-transitions-add"));
    const options = within(screen.getByRole("group", { name: "Add next steps" })).getAllByTestId(/^step-transition-option-/);
    expect(options.map((option) => option.textContent)).toEqual(["+Review", "+Done"]);

    fireEvent.click(screen.getByTestId("step-transition-option-s4"));
    fireEvent.click(screen.getByRole("button", { name: "Remove transition to Plan" }));
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await waitFor(() => {
      expect(mocks.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({ step_id: "s2", transitions_to: ["s4"] }),
        testProjectScope,
      );
    });
  });

  it("renders route decisions, conversation session directives, and unconfigured route state", () => {
    const routeWorkflows = [makeWorkflow("wf-r", [
      makeStep("r1", "wf-r", 0, { name: "Decide", step_type: "route", transitions_to: ["a1"] }),
      makeStep("a1", "wf-r", 1, { name: "Agent", step_type: "llm_inference" }),
    ])];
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
    const { rerender } = render(inspect(routeWorkflows, "r1"));
    expect(screen.getByTestId("route-decisions-section")).toBeInTheDocument();
    expect(screen.getAllByTestId("route-decision")).toHaveLength(2);

    mockUseStep(makeFullStep({ id: "r1", workflow_id: "wf-r", step_type: "route", config: { route_config: null } }));
    rerender(inspect(routeWorkflows, "r1"));
    expect(screen.getByTestId("route-config-unconfigured")).toBeInTheDocument();

    mockUseStep(makeFullStep({ id: "a1", workflow_id: "wf-r", name: "Agent", step_type: "llm_inference" }));
    vi.mocked(useSteps).mockReturnValue([routeStep]);
    rerender(inspect(routeWorkflows, "a1"));
    expect(screen.getByTestId("step-conversation-section")).toHaveTextContent("Decide · retry");
  });

  it("edits an execute step's script, output schema and context", async () => {
    const execWorkflows = [makeWorkflow("wf-e", [makeStep("e1", "wf-e", 0, { name: "Run", step_type: "execute" })])];
    mockUseStep(makeFullStep({
      id: "e1", workflow_id: "wf-e", name: "Run", step_type: "execute",
      config: { version: 1, script: "let x = 1;", context: null, output_schema: { type: "object" } },
    }));
    render(inspect(execWorkflows, "e1"));
    expect(screen.getByTestId("execute-script-section")).toBeInTheDocument();
    expect(screen.queryByTestId("step-harness-section")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.queryByTestId("step-harness-select")).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Output schema"), { target: { value: "" } });
    fireEvent.change(screen.getByLabelText("Context"), { target: { value: "[1]" } });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    expect(screen.getByText("Add an output schema")).toBeInTheDocument();
    expect(screen.getByText("Context must be a JSON object")).toBeInTheDocument();

    fireEvent.change(screen.getByLabelText("Output schema"), { target: { value: '{"type":"object"}' } });
    fireEvent.change(screen.getByLabelText("Context"), { target: { value: '{"limit":2}' } });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await waitFor(() => {
      expect(mocks.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({
          step_id: "e1",
          harness: null,
          config: { version: 1, script: "let x = 1;", output_schema: { type: "object" }, context: { limit: 2 } },
        }),
        testProjectScope,
      );
    });
  });

  it("renders stop boundary continuation and resets draft on step change", () => {
    const stopWorkflows = [makeWorkflow("wf-s", [
      makeStep("st1", "wf-s", 0, { name: "Pause", step_type: "stop", transitions_to: ["st2"] }),
      makeStep("st2", "wf-s", 1, { name: "Resume", step_type: "finish" }),
    ])];
    mockUseStep(makeFullStep({ id: "st1", workflow_id: "wf-s", name: "Pause", step_type: "stop", transitions_to: ["st2"], config: null }));
    const { rerender } = render(inspect(stopWorkflows, "st1"));
    expect(screen.getByText(/run boundary is not dispatched/)).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Resume/ })).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.getByTestId("step-editor")).toBeInTheDocument();
    rerender(inspect(stopWorkflows, "st2"));
    expect(screen.queryByTestId("step-editor")).not.toBeInTheDocument();
  });
});
