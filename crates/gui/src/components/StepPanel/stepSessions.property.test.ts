import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import type { StepType } from "../../bindings";
import { createStepOptions, draftFromStep, newStepDraft, STEP_TYPES, updateStepOptions } from "./stepDraft";
import { check, created, drawSessions, drawValidDraft, GRAPH, same, storedStep } from "./stepDraft.testkit";
import { EMPTY_GRAPH, type StepGraph } from "./stepGraph";

test("saving changes exactly the transition sessions that differ", () => {
  hegel.test((tc) => {
    const type = tc.draw(gs.sampledFrom<StepType>(["llm_inference", "execute", "wait_children", "human_input"]));
    const before = drawValidDraft(tc, type);
    const step = storedStep(created(before));
    const after = { ...draftFromStep(step), transitions: tc.draw(gs.arrays(gs.sampledFrom(["a", "b"]), { maxSize: 2, unique: true })), sessions: drawSessions(tc) };

    const update = updateStepOptions(after, step, GRAPH);
    check("options" in update, "generated sessions are valid");
    if (!("options" in update)) return;

    const sent = update.options.transition_sessions ?? {};
    const saved = Object.fromEntries(after.transitions.map((id) => [id, (id in sent ? sent[id] : step.transition_sessions?.[id]) ?? null]));

    check(after.transitions.every((id) => same(saved[id], after.sessions[id] ?? null)), "applying the update leaves every transition with its drafted session");
    check(Object.keys(sent).every((id) => after.transitions.includes(id)), "a removed transition carries no session");
    check(Object.entries(sent).every(([id, session]) => !same(session, step.transition_sessions?.[id] ?? null)), "unchanged sessions are not sent");
  });
});

test("only LLM inference steps can lend a conversation", () => {
  hegel.test((tc) => {
    const source = tc.draw(gs.sampledFrom(STEP_TYPES));
    const destination = tc.draw(gs.sampledFrom(STEP_TYPES));
    const [sourceRuntime, runtime] = [tc.draw(gs.sampledFrom(["claude", "codex", null])), tc.draw(gs.sampledFrom(["claude", "codex", null]))];
    const graph: StepGraph = {
      ...EMPTY_GRAPH,
      steps: [{ id: "a", name: "A", type: source, runtime: sourceRuntime }, { id: "b", name: "B", type: destination, runtime }],
    };

    const wait = createStepOptions({ ...newStepDraft("wait_children"), name: "Wait", childrenFork: "a" }, "wf", 0, graph);
    check(("options" in wait) === (source === "llm_inference"), "wait_children forks LLM inference steps only");
    check("options" in wait ? same(wait.options.config, { session: { mode: "fork", step_id: "a" }, output_schema: null }) : wait.errors.session !== undefined, "the error is on the conversation field");

    const edge = createStepOptions({ ...newStepDraft("execute"), name: "Run", script: "1", outputSchema: "{}", transitions: ["b"], sessions: { b: { mode: "fork", step_id: "a" } } }, "wf", 0, graph);
    const compatible = source === "llm_inference" && destination === "llm_inference" && (!sourceRuntime || !runtime || sourceRuntime === runtime);
    check(("options" in edge) === compatible, "a transition session needs two LLM inference steps on one provider");
    check("options" in edge || edge.errors["transition_sessions.b"] !== undefined, "the error is on the transition");
  });
});
