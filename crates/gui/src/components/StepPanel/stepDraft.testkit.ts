import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { CreateStepOptions, JsonValue, SessionDirective, Step, StepHarness, StepType } from "../../bindings";
import { EMPTY_AGENT_CONFIG, HARNESS_AGENT_KEYS, type AgentConfigDraft } from "./agentConfig";
import { createStepOptions, harnessesFor, newStepDraft, STEP_TYPES, withType, type StepDraft, type TransitionSessions } from "./stepDraft";
import { routeDraft } from "./routeConfig";
import { EMPTY_GRAPH, type StepGraph } from "./stepGraph";
import { QUESTION_TYPES, type Question } from "./structuredQuestions";

export function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

export const same = (a: unknown, b: unknown): boolean => JSON.stringify(a) === JSON.stringify(b);

export const HARNESSES = Object.keys(HARNESS_AGENT_KEYS) as StepHarness[];

const prose = gs.sampledFrom(["", " ", "Be terse", "Check {{ task.title }}", "  padded  ", "line\nbreak"]);
export const words = gs.sampledFrom(["Read", "Edit", "Bash(git:*)", "mcp__vtb", "./plugins", "a b"]);
const ids = gs.sampledFrom(["risk", "has_tests", "Needs Review", "q1", "ok"]);

function drawQuestion(tc: hegel.TestCase, id: string): Question {
  const levels = tc.draw(gs.integers({ minValue: 2, maxValue: 10 }));

  return {
    id,
    type: tc.draw(gs.sampledFrom(QUESTION_TYPES)),
    instructions: tc.draw(gs.sampledFrom(["Is it risky?", "Rate the plan", "Pick one"])),
    yes: tc.draw(gs.sampledFrom(["", "It is risky"])),
    no: tc.draw(gs.sampledFrom(["", "It is safe"])),
    options: tc.draw(gs.arrays(gs.sampledFrom(["low", "mid", "high", "Very High"]), { minSize: 1, maxSize: 4, unique: true })).map((key) => ({
      key,
      description: tc.draw(gs.sampledFrom(["", "When unsure"])),
    })),
    levels: Array.from({ length: levels }, (_, index) => `level ${String(index)}`),
  };
}

export function drawQuestions(tc: hegel.TestCase): Question[] {
  return tc.draw(gs.arrays(ids, { minSize: 1, maxSize: 4, unique: true })).map((id) => drawQuestion(tc, id));
}

export function drawAgent(tc: hegel.TestCase): AgentConfigDraft {
  return {
    ...EMPTY_AGENT_CONFIG,
    provider: tc.draw(gs.sampledFrom(["", "openrouter"])),
    model: tc.draw(gs.sampledFrom(["", "claude-opus", " gpt-5 "])),
    fallback_model: tc.draw(gs.sampledFrom(["", "claude-sonnet"])),
    codex_model_provider: tc.draw(gs.sampledFrom(["", "azure"])),
    reasoning_effort: tc.draw(gs.sampledFrom(["", "low", "max", "bogus"])),
    speed_tier: tc.draw(gs.sampledFrom(["", "fast"])),
    personality: tc.draw(gs.sampledFrom(["", "friendly"])),
    verbosity: tc.draw(gs.sampledFrom(["", "high"])),
    system_prompt: tc.draw(prose),
    append_system_prompt: tc.draw(prose),
    permission_mode: tc.draw(gs.sampledFrom(["", "plan", "acceptEdits"])),
    max_budget_usd: tc.draw(gs.sampledFrom(["", "2.5", "0"])),
    agents: tc.draw(gs.sampledFrom(["", '{"reviewer":{"description":"Reviews"}}'])),
    json_schema: tc.draw(gs.sampledFrom(["", '{"type":"object"}'])),
    tools: tc.draw(gs.arrays(words, { maxSize: 3, unique: true })),
    allowed_tools: tc.draw(gs.arrays(words, { maxSize: 3, unique: true })),
    disallowed_tools: tc.draw(gs.arrays(words, { maxSize: 3, unique: true })),
    mcp_config: tc.draw(gs.arrays(words, { maxSize: 2, unique: true })),
    plugin_dirs: tc.draw(gs.arrays(words, { maxSize: 2, unique: true })),
  };
}

export const GRAPH: StepGraph = {
  ...EMPTY_GRAPH,
  steps: ["a", "b"].map((id) => ({ id, name: id, type: "llm_inference", runtime: "claude" })),
};

const routeTo = (step_id: string): JsonValue => ({
  version: 1,
  match_policy: "exactly_one",
  rules: [{ id: "go", when: { ref: "task.level", op: "in", value: ["epic", "ticket", "task"] }, transition: { type: "intra_workflow", step_id } }],
});

export function drawSessions(tc: hegel.TestCase): TransitionSessions {
  const session = gs.sampledFrom<SessionDirective | null>([null, { mode: "new" }, { mode: "resume" }, { mode: "fork", step_id: "b" }]);

  return Object.fromEntries(["a", "b"].flatMap((id) => {
    const drawn = tc.draw(session);
    return drawn ? [[id, drawn]] : [];
  }));
}

export function drawDraft(tc: hegel.TestCase, type: StepType = tc.draw(gs.sampledFrom(STEP_TYPES))): StepDraft {
  const base = withType(newStepDraft(), type);
  const harness = base.harness && tc.draw(gs.sampledFrom([...harnessesFor(type)]));

  return {
    ...base,
    harness,
    name: tc.draw(gs.sampledFrom(["Plan", " Review ", "Transform"])),
    goal: tc.draw(prose),
    transitions: type === "stop" || type === "route" ? ["a"] : tc.draw(gs.arrays(gs.sampledFrom(["a", "b"]), { maxSize: 2, unique: true })),
    prompt: tc.draw(prose),
    agents: tc.draw(gs.arrays(words, { maxSize: 2, unique: true })),
    skills: tc.draw(gs.arrays(words, { maxSize: 2, unique: true })),
    agent: { ...drawAgent(tc), provider: harness === "acp" ? "openrouter" : tc.draw(gs.sampledFrom(["", "openrouter"])) },
    outputSchema: tc.draw(gs.sampledFrom(type === "execute" ? ['{"type":"object"}'] : ["", '{"type":"object"}'])),
    script: "#{ total: 1 }",
    context: tc.draw(gs.sampledFrom(["", '{"limit":2}'])),
    provider: "typesafe",
    model: "jev",
    state: tc.draw(gs.sampledFrom(['{"diff":"{{ task.title }}"}', "{{ execution.previous_output }}"])),
    questions: { mode: "builder", list: drawQuestions(tc), raw: "" },
    route: routeDraft(tc.draw(gs.sampledFrom<JsonValue>([null, { source: "output" }, routeTo("a")]))),
    childrenFork: tc.draw(gs.sampledFrom(["", "a", "b"])),
    role: tc.draw(prose),
    question: tc.draw(prose),
    artifact: tc.draw(gs.sampledFrom(["", "plan", " findings "])),
    sessions: drawSessions(tc),
    persist: tc.draw(gs.booleans()),
    artifactName: tc.draw(gs.sampledFrom(["findings", "  plan  "])),
  };
}

export const shaped = (draft: StepDraft): boolean => draft.type === "structured_inference" || (draft.type !== "route" && draft.outputSchema !== "");

export function drawValidDraft(tc: hegel.TestCase, type?: StepType): StepDraft {
  const draft = drawDraft(tc, type);
  return { ...draft, persist: draft.persist && shaped(draft) };
}

export function storedStep(options: CreateStepOptions): Step & { id: string } {
  return {
    id: "s1",
    name: options.name,
    workflow_id: options.workflow_id,
    goal: options.goal,
    step_type: options.step_type ?? "llm_inference",
    harness: options.harness ?? null,
    config: (options.config ?? null) as Step["config"],
    persistence_options: options.persistence_options ?? null,
    transitions_to: options.transitions_to,
    transition_sessions: options.transition_sessions ?? {},
    order: options.order,
  } as Step & { id: string };
}

export function created(draft: StepDraft): CreateStepOptions {
  const built = createStepOptions(draft, "wf", 3, GRAPH);
  if ("errors" in built) throw new Error(`generated draft must be valid: ${JSON.stringify(built.errors)}`);
  return built.options;
}
