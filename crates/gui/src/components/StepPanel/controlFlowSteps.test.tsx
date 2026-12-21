import { beforeEach, describe, expect, it, vi } from "vitest";
import type { JsonValue, SessionDirective, Step } from "../../bindings";
import { queryClient } from "../../query/queryClient";
import { chooseDropdownValue, dropdownOptionValues } from "../../test/dropdown";
import { makePipelineStep as makeStep, makePipelineWorkflow as makeWorkflow } from "../../test/pipelineFixtures";
import { fireEvent, render, screen, testProjectScope, waitFor, within } from "../../test/test-utils";
import { StepEditForm } from "./StepEditForm";
import type { StepGraph } from "./stepGraph";
import { useStepGraph } from "./useStepGraph";
import { SELECTED_PROJECT_TARGET } from "../../query/projectTarget";

vi.mock("../shared/PanelCode", () => ({
  PanelCode: ({ source, label, onChange }: import("../shared/PanelCode").PanelCodeProps) => (
    <textarea aria-label={label} value={source} onChange={(event) => onChange?.(event.target.value)} />
  ),
}));

const mocks = vi.hoisted(() => ({ updateStep: vi.fn(), getStep: vi.fn(), getSharedSettings: vi.fn(), getSupportedLocalChatHarnesses: vi.fn() }));

vi.mock("../../bindings", () => ({ commands: mocks }));

const ok = <T,>(data: T) => ({ status: "ok", data });

const WORKFLOW = makeWorkflow("wf", [
  makeStep("triage", "wf", 0, { name: "Triage", step_type: "structured_inference", transitions_to: ["edited"] }),
  makeStep("edited", "wf", 1, { name: "Edited", step_type: "route" }),
  makeStep("build", "wf", 2, { name: "Build" }),
  makeStep("review", "wf", 3, { name: "Review" }),
  makeStep("other", "wf", 4, { name: "Other harness" }),
  makeStep("done", "wf", 5, { name: "Done", step_type: "finish" }),
], { transitions: [{ id: "t1", from_workflow_id: "wf", to_workflow_id: "deploy", target_step_id: null, label: "" }] });

const WORKFLOWS = [WORKFLOW, makeWorkflow("deploy", [], { name: "Deploy" })];

const HARNESS: Partial<Record<string, string>> = { build: "claude", review: "claude", other: "codex" };

const TRIAGE = { severity: { type: "choice", instructions: "How bad?", criteria: { low: null, high: null } } };

const detail = (id: string) => ({
  id,
  name: id,
  step_type: id === "triage" ? "structured_inference" : HARNESS[id] ? "llm_inference" : "finish",
  harness: HARNESS[id] ?? null,
  config: id === "triage" ? { questions: TRIAGE } : null,
});

function stored(type: Step["step_type"], config: JsonValue, transitions: string[] = [], sessions: Record<string, SessionDirective> = {}): Step & { id: string } {
  return {
    id: "edited", name: "Edited", workflow_id: "wf", goal: null, order: 1, step_type: type, harness: "claude",
    config: config as unknown as Step["config"], persistence_options: null, transitions_to: transitions, transition_sessions: sessions,
  } as Step & { id: string };
}

function Editor({ step, onGraph }: { step: Step & { id: string }; onGraph: (graph: StepGraph) => void }) {
  const graph = useStepGraph(WORKFLOW, WORKFLOWS, step.id, SELECTED_PROJECT_TARGET);
  onGraph(graph);

  return <StepEditForm step={step} graph={graph} scope={testProjectScope} onSaved={vi.fn()} onCancel={vi.fn()} />;
}

async function edit(step: Step & { id: string }) {
  const onGraph = vi.fn<(graph: StepGraph) => void>();
  render(<Editor step={step} onGraph={onGraph} />);
  await waitFor(() => { expect(onGraph.mock.lastCall?.[0].steps.find(({ id }) => id === "other")?.runtime).toBe("codex"); });
}

const typeIn = (label: string, value: string) => { fireEvent.change(screen.getByLabelText(label), { target: { value } }); };
const choose = (name: string, value: string, scope = within(document.body)) => { chooseDropdownValue(scope.getByRole("button", { name }), value); };
const save = () => { fireEvent.click(screen.getByRole("button", { name: "Save step" })); };
const saved = async () => {
  await waitFor(() => { expect(mocks.updateStep).toHaveBeenCalledTimes(1); });
  return mocks.updateStep.mock.calls[0]?.[0] as Record<string, unknown>;
};

beforeEach(() => {
  vi.clearAllMocks();
  queryClient.clear();
  mocks.updateStep.mockResolvedValue(ok({}));
  mocks.getStep.mockImplementation((id: string) => Promise.resolve(ok(detail(id))));
  mocks.getSharedSettings.mockResolvedValue(ok({ acp_providers: [], providers: [] }));
  mocks.getSupportedLocalChatHarnesses.mockResolvedValue(ok({ default_harness: "claude", default_provider: "anthropic", harnesses: [], providers: [] }));
});

describe("control-flow step editors", () => {
  it("builds a route on the previous step's answers and connects its destinations", async () => {
    await edit(stored("route", { route_config: null }));

    fireEvent.click(screen.getByRole("button", { name: "Add rule" }));
    typeIn("Rule name", "urgent");
    expect(screen.getByRole("button", { name: "Condition 1 field" })).toHaveTextContent("severity.choice");
    choose("Condition 1 value", "high");
    save();
    expect(screen.getByText("Pick where to go")).toBeInTheDocument();
    expect(mocks.updateStep).not.toHaveBeenCalled();

    choose("Go to", "step:build");
    expect(screen.queryByText("Pick where to go")).not.toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    choose("Conversation", "fork");
    expect(dropdownOptionValues(screen.getByRole("button", { name: "From" }))).toEqual(["", "review"]);
    choose("From", "review");

    fireEvent.click(screen.getByRole("button", { name: "Add fallback" }));
    choose("Go to", "workflow:deploy", within(screen.getByTestId("route-fallback")));
    save();

    expect(await saved()).toMatchObject({
      transitions_to: ["build"],
      config: {
        route_config: {
          version: 1,
          match_policy: "exactly_one",
          rules: [{
            id: "urgent",
            when: { ref: "previous_output.severity.choice", op: "eq", value: "high" },
            transition: { type: "intra_workflow", step_id: "build" },
            session: { mode: "fork", step_id: "review" },
          }],
          default: { transition: { type: "inter_workflow", workflow_id: "deploy" } },
        },
      },
    });
  });

  it("keeps a nested route as JSON and shows Sacrum's rule error on the rule's card", async () => {
    const nested = { version: 1, match_policy: "exactly_one", rules: [{ id: "a", when: { not: { ref: "task.level", op: "eq", value: "epic" } }, transition: { type: "intra_workflow", step_id: "build" } }] };
    await edit(stored("route", { route_config: nested }, ["build"]));

    fireEvent.click(screen.getByRole("radio", { name: "Builder" }));
    expect(screen.getByRole("alert")).toHaveTextContent("keep editing it as JSON");
    expect(screen.getByLabelText("Route config")).toHaveValue(JSON.stringify(nested, null, 2));

    const flat = { ...nested, rules: [{ ...nested.rules[0], when: { ref: "task.level", op: "eq", value: "epic" } }] };
    typeIn("Route config", JSON.stringify(flat));
    fireEvent.click(screen.getByRole("radio", { name: "Builder" }));

    mocks.updateStep.mockResolvedValue({ status: "error", error: { message: "Invalid input: route_config: $.rules[0].when: overlaps for task.level=\"epic\" (path: update_workflow_step)" } });
    save();
    expect(await within(screen.getByTestId("route-rule")).findByText('This rule overlaps for task.level="epic"')).toBeInTheDocument();
  });

  it("forks children from an LLM inference step only, and clears the fork", async () => {
    await edit(stored("wait_children", { output_schema: null, session: { mode: "fork", step_id: "review" } }));

    const picker = screen.getByTestId("step-children-session");
    expect(picker).toHaveTextContent("Fork of Review");
    expect(dropdownOptionValues(picker)).toEqual(["", "build", "review", "other"]);

    chooseDropdownValue(picker, "");
    save();
    expect(await saved()).toMatchObject({ config: { session: null } });
  });

  it("refuses to save a children fork of a step without a conversation", async () => {
    await edit(stored("wait_children", { output_schema: null, session: { mode: "fork", step_id: "done" } }));

    save();
    expect(screen.getByText("“Done” has no conversation; pick an LLM inference step")).toBeInTheDocument();
    expect(mocks.updateStep).not.toHaveBeenCalled();
  });

  it("edits a human_input step's question, role, artifact and answer schema and saves its answer", async () => {
    await edit(stored("human_input", { version: 2, role: null, question: "Ship it?", artifact: null, output_schema: null }));

    expect(screen.getByLabelText("Question")).toHaveValue("Ship it?");
    typeIn("Question", "Ship {{ task.title }}?");
    typeIn("Role", "Ask one question at a time");
    typeIn("Answer artifact", "plan");
    fireEvent.click(screen.getByRole("switch", { name: "Save output as artifact" }));
    typeIn("Artifact name", "decision");
    save();
    expect(screen.getByText("Saving needs an output schema")).toBeInTheDocument();

    typeIn("Output schema", '{"type":"object"}');
    save();
    expect(await saved()).toMatchObject({
      config: { question: "Ship {{ task.title }}?", role: "Ask one question at a time", artifact: "plan", output_schema: { type: "object" } },
      persistence_options: { artifact: { logical_name: "decision" } },
    });
  });

  it("sets and clears conversations on transitions into LLM inference steps", async () => {
    await edit(stored("execute", { version: 1, script: "1", output_schema: {}, context: null }, ["build", "review", "done"], { review: { mode: "resume" } }));

    expect(screen.queryByRole("button", { name: "Conversation in Done" })).not.toBeInTheDocument();
    choose("Conversation in Build", "resume");
    choose("Conversation in Review", "new");
    save();

    expect(await saved()).toMatchObject({ transitions_to: null, transition_sessions: { build: { mode: "resume" }, review: null } });
  });
});
