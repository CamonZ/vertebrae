import { beforeEach, describe, expect, it, vi } from "vitest";
import type { StepType } from "../../bindings";
import { SELECTED_PROJECT_TARGET } from "../../query/projectTarget";
import { queryClient } from "../../query/queryClient";
import { useUIStore } from "../../stores/uiStore";
import { chooseDropdownValue, dropdownOptionValues } from "../../test/dropdown";
import { makePipelineStep as makeStep, makePipelineWorkflow as makeWorkflow } from "../../test/pipelineFixtures";
import { fireEvent, render, screen, testProjectScope, waitFor, within } from "../../test/test-utils";
import { STEP_TYPES } from "./stepDraft";
import { StepDraftPanel } from "./StepDraftPanel";

vi.mock("../shared/PanelCode", () => ({
  PanelCode: ({ source, label, onChange }: import("../shared/PanelCode").PanelCodeProps) => (
    <textarea aria-label={label} value={source} onChange={(event) => onChange?.(event.target.value)} />
  ),
}));

const mocks = vi.hoisted(() => ({
  createStep: vi.fn(),
  getSharedSettings: vi.fn(),
  getSupportedLocalChatHarnesses: vi.fn(),
}));

vi.mock("../../bindings", () => ({ commands: mocks }));

const BUILD = makeWorkflow("wf-build", [
  makeStep("s1", "wf-build", 0, { name: "Plan" }),
  makeStep("s2", "wf-build", 1, { name: "Ship", step_type: "finish" }),
], { name: "Build" });

vi.mock("../../hooks/usePipelineSummary", () => ({ usePipelineSummary: () => ({ summary: { workflows: [BUILD] } }) }));

const ok = <T,>(data: T) => ({ status: "ok", data });

function renderPanel() {
  render(<StepDraftPanel workflowId="wf-build" target={SELECTED_PROJECT_TARGET} closing={false} onExitAnimationEnd={vi.fn()} onClose={vi.fn()} />);
}

const typeIn = (label: string, value: string) => { fireEvent.change(screen.getByLabelText(label), { target: { value } }); };

const REQUIRED: Partial<Record<StepType, () => void>> = {
  structured_inference: () => {
    typeIn("State", '{"diff":"{{ task.title }}"}');
    fireEvent.click(screen.getByRole("button", { name: "Add question" }));
    typeIn("Instructions", "Is it risky?");
  },
  execute: () => {
    typeIn("Rhai script", "#{ total: 1 }");
    typeIn("Output schema", '{"type":"object"}');
  },
  stop: () => {
    fireEvent.click(screen.getByTestId("step-transitions-add"));
    fireEvent.click(screen.getByTestId("step-transition-option-s2"));
  },
};

const CLAUDE_MODELS = [{ id: "opus", label: "Opus" }, { id: "sonnet", label: "Sonnet" }];

const CATALOG = {
  default_harness: "claude",
  default_provider: "anthropic",
  harnesses: [
    { harness: "claude", label: "Claude", available: true, unavailable_reason: null, default_model_id: "opus", models: CLAUDE_MODELS, default_reasoning_effort: null, reasoning_efforts: [], supports_resume: true },
    { harness: "codex", label: "Codex", available: true, unavailable_reason: null, default_model_id: "gpt-5", models: [{ id: "gpt-5", label: "GPT-5" }], default_reasoning_effort: null, reasoning_efforts: [], supports_resume: true },
  ],
  providers: [
    { id: "anthropic", label: "Anthropic", harness: "claude", custom: false, available: true, unavailable_reason: null, models: null, default_model_id: "opus" },
    { id: "openai", label: "OpenAI", harness: "codex", custom: false, available: true, unavailable_reason: null, models: null, default_model_id: "gpt-5" },
    { id: "lab", label: "lab", harness: "codex", custom: true, available: true, unavailable_reason: null, models: [{ id: "qwen-coder", label: "qwen-coder" }], default_model_id: "qwen-coder" },
  ],
};

const SETTINGS = {
  acp_providers: [],
  providers: [{ id: "acme", harness: "typesafe", models: ["jev-acme"], default_model: "jev-acme" }],
};

beforeEach(() => {
  vi.clearAllMocks();
  queryClient.clear();
  mocks.createStep.mockResolvedValue(ok({ id: "s-new" }));
  mocks.getSharedSettings.mockResolvedValue(ok(SETTINGS));
  mocks.getSupportedLocalChatHarnesses.mockResolvedValue(ok(CATALOG));
});

const providersLoaded = async (type: "llm_inference" | "structured_inference") => {
  await waitFor(() => { expect(queryClient.getQueryData(["stepProviders", type])).toBeDefined(); });
};

const HARNESS_BY_TYPE: Partial<Record<StepType, string | null>> = { execute: null, structured_inference: "typesafe" };

describe("StepDraftPanel", () => {
  it.each(STEP_TYPES)("creates a %s step in one call and returns to the workflow", async (type) => {
    const openWorkflow = vi.spyOn(useUIStore.getState(), "openWorkflow");
    renderPanel();

    typeIn("Step name", `New ${type}`);
    chooseDropdownValue(screen.getByTestId("step-type-select"), type);
    REQUIRED[type]?.();
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));

    await waitFor(() => { expect(mocks.createStep).toHaveBeenCalledTimes(1); });
    const [options, scope] = mocks.createStep.mock.calls[0] as [Record<string, unknown>, unknown];

    expect(scope).toEqual(testProjectScope);
    expect(options).toMatchObject({ workflow_id: "wf-build", name: `New ${type}`, step_type: type, order: 2, harness: HARNESS_BY_TYPE[type] === undefined ? "claude" : HARNESS_BY_TYPE[type] });
    await waitFor(() => { expect(openWorkflow).toHaveBeenCalledWith("wf-build", SELECTED_PROJECT_TARGET); });
  });

  it("sets the full agent config, persistence and goal before the first save", async () => {
    renderPanel();

    typeIn("Step name", "Review");
    typeIn("Goal", "Find risky changes");
    typeIn("System prompt", "Be terse");
    chooseDropdownValue(screen.getByRole("button", { name: "Permission mode" }), "plan");
    typeIn("Budget (USD)", "2.5");

    const tools = screen.getByLabelText("Tools");
    fireEvent.change(tools, { target: { value: "Read, Grep" } });
    fireEvent.keyDown(tools, { key: "Enter" });
    expect(within(screen.getByRole("list", { name: "Tools" })).getAllByRole("listitem")).toHaveLength(2);

    typeIn("Output schema", '{"type":"object"}');
    fireEvent.click(screen.getByRole("switch", { name: "Save output as artifact" }));
    typeIn("Artifact name", "findings");
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));

    await waitFor(() => { expect(mocks.createStep).toHaveBeenCalledTimes(1); });
    expect(mocks.createStep.mock.calls[0]?.[0]).toMatchObject({
      goal: "Find risky changes",
      config: { agent_config: { system_prompt: "Be terse", permission_mode: "plan", max_budget_usd: 2.5, tools: ["Read", "Grep"] }, output_schema: { type: "object" } },
      persistence_options: { artifact: { logical_name: "findings" } },
    });
  });

  it("builds questions that match the JSON view and keys validation errors by field", async () => {
    renderPanel();

    typeIn("Step name", "Triage");
    chooseDropdownValue(screen.getByTestId("step-type-select"), "structured_inference");

    fireEvent.click(screen.getByRole("button", { name: "Create step" }));
    expect(screen.getByText("Add the state the questions are asked about")).toBeInTheDocument();
    expect(screen.getByText("Add at least one question")).toBeInTheDocument();
    expect(mocks.createStep).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Add question" }));
    typeIn("Question id", "severity");
    chooseDropdownValue(screen.getByRole("button", { name: "Answer type" }), "choice");
    typeIn("Instructions", "How severe is it?");
    typeIn("Option 1 name", "low");
    fireEvent.click(screen.getByRole("button", { name: "Add option" }));
    typeIn("Option 2 name", "high");
    typeIn("Option 2 description", "Blocks release");

    fireEvent.click(screen.getByRole("radio", { name: "JSON" }));
    const json = JSON.parse(screen.getByLabelText<HTMLTextAreaElement>("Questions JSON").value) as unknown;
    expect(json).toEqual({ severity: { type: "choice", instructions: "How severe is it?", criteria: { low: null, high: "Blocks release" } } });

    typeIn("State", "{{ execution.previous_output }}");
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));

    await waitFor(() => { expect(mocks.createStep).toHaveBeenCalledTimes(1); });
    expect(mocks.createStep.mock.calls[0]?.[0]).toMatchObject({ harness: "typesafe", config: { provider: "typesafe", model: "jev-latest", questions: json, state: "{{ execution.previous_output }}" } });
  });

  it("keys a server error to the field its path names", async () => {
    mocks.createStep.mockResolvedValue({ status: "error", error: { message: "config.context: is invalid" } });
    renderPanel();

    typeIn("Step name", "Transform");
    chooseDropdownValue(screen.getByTestId("step-type-select"), "execute");
    REQUIRED.execute?.();
    typeIn("Context", '{"limit":2}');
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));

    await waitFor(() => { expect(screen.getByText("This field is invalid")).toBeInTheDocument(); });
    expect(screen.getByRole("alert")).toHaveTextContent("Fix the highlighted fields");
  });

  it("edits code in an expanded editor and returns to the form with Escape", async () => {
    const openWorkflow = vi.spyOn(useUIStore.getState(), "openWorkflow");
    renderPanel();

    typeIn("Step name", "Price");
    chooseDropdownValue(screen.getByTestId("step-type-select"), "execute");
    typeIn("Output schema", '{"type":"object"}');
    fireEvent.click(screen.getByRole("button", { name: "Expand Rhai script" }));

    const expanded = screen.getByRole("group", { name: "Rhai script editor" });
    fireEvent.change(within(expanded).getByLabelText("Rhai script"), { target: { value: "let total = 1;\n#{ total: total }" } });
    fireEvent.keyDown(within(expanded).getByLabelText("Rhai script"), { key: "Escape" });

    expect(screen.queryByRole("group", { name: "Rhai script editor" })).not.toBeInTheDocument();
    expect(openWorkflow).not.toHaveBeenCalled();
    expect(screen.getByLabelText("Rhai script")).toHaveValue("let total = 1;\n#{ total: total }");

    fireEvent.click(screen.getByRole("button", { name: "Create step" }));
    await waitFor(() => { expect(mocks.createStep).toHaveBeenCalledTimes(1); });
    expect(mocks.createStep.mock.calls[0]?.[0]).toMatchObject({ config: { script: "let total = 1;\n#{ total: total }" } });
  });

  it("derives the harness and model list from the chosen provider", async () => {
    renderPanel();

    typeIn("Step name", "Implement");
    await providersLoaded("llm_inference");
    expect(screen.getByTestId("step-provider-select")).toHaveTextContent("Anthropic");
    expect(screen.queryByTestId("step-harness-select")).not.toBeInTheDocument();
    expect(screen.getByText("Runs on the Claude harness")).toBeInTheDocument();

    chooseDropdownValue(screen.getByTestId("step-model-select"), "sonnet");
    chooseDropdownValue(screen.getByTestId("step-provider-select"), "lab");
    expect(screen.getByText("Runs on the Codex harness")).toBeInTheDocument();
    expect(screen.getByTestId("step-model-select")).toHaveTextContent("Provider default");

    chooseDropdownValue(screen.getByTestId("step-model-select"), "qwen-coder");
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));

    await waitFor(() => { expect(mocks.createStep).toHaveBeenCalledTimes(1); });
    expect(mocks.createStep.mock.calls[0]?.[0]).toMatchObject({ harness: "codex", config: { agent_config: { provider: "lab", model: "qwen-coder" } } });
  });

  it("offers only System1 providers for a System1 inference step", async () => {
    renderPanel();

    typeIn("Step name", "Triage");
    chooseDropdownValue(screen.getByTestId("step-type-select"), "structured_inference");
    await providersLoaded("structured_inference");
    expect(screen.getByTestId("step-provider-select")).toHaveTextContent("TypeSafe");

    expect(dropdownOptionValues(screen.getByTestId("step-provider-select"))).toEqual(["typesafe", "acme"]);

    chooseDropdownValue(screen.getByTestId("step-provider-select"), "acme");
    expect(screen.getByTestId("step-model-select")).toHaveTextContent("jev-acme");
    expect(screen.getByText("Runs on the TypeSafe harness")).toBeInTheDocument();
  });
});
