import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { test } from "vitest";
import type { JsonValue, SessionDirective } from "../../bindings";
import { isObject, sameJson, type JsonObject } from "./jsonObjects";
import { removeAt, replaceAt } from "./listItems";
import { routeDraft, routeValue, switchRouteMode } from "./routeConfig";
import {
  conditionSubjects,
  connectTargets,
  EMPTY_ROUTE,
  newCondition,
  newDecision,
  newRule,
  operatorsFor,
  OUTPUT_PREFIX,
  takesList,
  TASK_LEVELS,
  withConditions,
  withOperator,
  withTarget,
  type Condition,
  type Decision,
  type RouteDraft,
  type RouteRule,
  type RouteTarget,
} from "./routeDraft";
import { sacrumAccepts, type ContractGraph } from "./routeContract.testkit";
import { serverErrorField } from "./serverErrors";
import type { StepGraph } from "./stepGraph";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

const same = (a: unknown, b: unknown): boolean => JSON.stringify(a) === JSON.stringify(b);

const GRAPH: StepGraph = {
  selfId: "route",
  steps: [
    { id: "route", name: "Decide", type: "route", runtime: null },
    { id: "build", name: "Build", type: "llm_inference", runtime: "claude" },
    { id: "review", name: "Review", type: "llm_inference", runtime: "claude" },
    { id: "codex", name: "Second opinion", type: "llm_inference", runtime: "codex" },
    { id: "gate", name: "Approve", type: "human_input", runtime: null },
    { id: "done", name: "Done", type: "finish", runtime: null },
  ],
  workflows: [{ id: "deploy", name: "Deploy" }],
  inputs: [
    { path: "verdict", type: "string", options: ["pass", "fail"], required: true },
    { path: "review.risk", type: "number", options: null, required: true },
    { path: "blocked", type: "boolean", options: null, required: false },
  ],
};

const STEP_TARGETS = ["build", "review", "codex", "gate", "done"];

const INFERENCE: Partial<Record<string, string>> = { build: "claude", review: "claude", codex: "codex" };

const ruleIds = gs.sampledFrom(["retry", "pass", "rule-1", "needs.review", "v2_ok"]);
const texts = gs.sampledFrom(["pass", "fail", "needs work", "a,b", " padded", "Ünicode"]);
const numbers = gs.sampledFrom([0, 1, 3, 0.25, -2.5]);
const counts = gs.integers({ minValue: 1, maxValue: 9 });

const listOf = <T,>(tc: hegel.TestCase, items: gs.Generator<T>): T[] => tc.draw(gs.arrays(items, { minSize: 1, maxSize: 3, unique: true }));

const pick = <T,>(tc: hegel.TestCase, items: readonly T[]): T => tc.draw(gs.sampledFrom([...items]));

function drawPredicate(tc: hegel.TestCase): JsonObject {
  const kind = pick(tc, ["level", "tags", "visits", "text", "number", "boolean"] as const);
  const scalarOrList = (ref: string, ops: readonly string[], values: gs.Generator<JsonValue>): JsonObject => {
    const op = pick(tc, ops);
    return { ref, op, value: ["in", "contains_any", "contains_all"].includes(op) ? listOf(tc, values) : tc.draw(values) };
  };
  const ordered = ["eq", "neq", "in", "lt", "lte", "gt", "gte"];

  if (kind === "level") return scalarOrList("task.level", ["eq", "neq", "in"], gs.sampledFrom(TASK_LEVELS));
  if (kind === "tags") return scalarOrList("task.tags", ["contains", "contains_any", "contains_all"], texts);
  if (kind === "visits") return scalarOrList("execution.step_visit_count", ordered, counts);
  if (kind === "text") return scalarOrList("previous_output.verdict", ["eq", "neq", "in"], texts);
  if (kind === "number") return scalarOrList(pick(tc, ["previous_output.review.risk", "previous_output.p.probabilities.2"]), ordered, numbers);
  return scalarOrList("previous_output.blocked", ["eq", "neq"], gs.booleans());
}

function drawExpression(tc: hegel.TestCase, depth: number): JsonObject {
  const kind = pick(tc, depth === 0 ? (["predicate"] as const) : (["predicate", "predicate", "all", "any", "not"] as const));

  if (kind === "predicate") return drawPredicate(tc);
  if (kind === "not") return { not: drawExpression(tc, depth - 1) };
  return { [kind]: Array.from({ length: tc.draw(gs.integers({ minValue: 1, maxValue: 3 })) }, () => drawExpression(tc, depth - 1)) };
}

function drawSession(tc: hegel.TestCase, destination: string | null): JsonObject | null {
  if (destination !== null && !INFERENCE[destination]) return null;

  const sources = destination === null ? Object.keys(INFERENCE) : Object.keys(INFERENCE).filter((id) => INFERENCE[id] === INFERENCE[destination]);
  const mode = pick(tc, ["none", "new", "resume", "fork"]);
  if (mode === "none") return null;
  if (mode === "new") return { mode };

  return destination !== null && tc.draw(gs.booleans()) ? { mode } : { mode, step_id: pick(tc, sources) };
}

function drawDecision(tc: hegel.TestCase): JsonObject {
  const destination = pick(tc, [...STEP_TARGETS, null]);
  const session = drawSession(tc, destination);
  const handoff = pick(tc, [undefined, {}, { summary: "{{ execution.previous_output.verdict }}", nested: { n: 1 } }]);

  return {
    transition: destination === null ? { type: "inter_workflow", workflow_id: "deploy" } : { type: "intra_workflow", step_id: destination },
    ...(handoff !== undefined && { handoff }),
    ...(session && { session }),
  };
}

function drawConfig(tc: hegel.TestCase): JsonObject {
  return {
    version: 1,
    match_policy: "exactly_one",
    rules: listOf(tc, ruleIds).map((id) => ({ id, when: drawExpression(tc, 2), ...drawDecision(tc) })),
    default: drawDecision(tc),
  };
}

const isPredicate = (value: JsonValue): boolean => isObject(value) && "ref" in value;

function isFlat(when: JsonValue | undefined): boolean {
  if (!isObject(when)) return false;

  const listed = when.all ?? when.any;
  return isPredicate(when) || (Array.isArray(listed) && listed.every(isPredicate));
}

const contract = (transitions: readonly string[]): ContractGraph => ({ transitions, workflows: ["deploy"], runtimes: INFERENCE });

const submitted = (draft: RouteDraft, transitions: readonly string[]) => routeValue(draft, transitions, GRAPH);

test("opening and saving any stored route sends the same config", () => {
  hegel.test((tc) => {
    const config = drawConfig(tc);
    const draft = routeDraft(config);
    const built = submitted(draft, STEP_TARGETS);

    check("value" in built && sameJson(built.value, config), "an untouched route must be sent back unchanged");
    check((draft.mode === "builder") === (config.rules as JsonObject[]).every((rule) => isFlat(rule.when)), "the builder opens exactly the routes without nested or negated conditions");
    check(draft.mode === "raw" || sacrumAccepts(config, contract(STEP_TARGETS)), "every config shown in the builder follows the contract");
  });
});

test("a route with anything the builder does not model stays JSON", () => {
  hegel.test((tc) => {
    const config = drawConfig(tc);
    const rules = config.rules as JsonObject[];
    const index = tc.draw(gs.integers({ minValue: 0, maxValue: rules.length - 1 }));
    const rule = rules[index] ?? {};

    const altered = pick(tc, [
      { ...config, note: "x" },
      { ...config, version: 2 },
      { ...config, match_policy: "first" },
      { ...config, default: null },
      { ...config, rules: replaceAt(rules, index, { ...rule, label: "x" }) },
      { ...config, rules: replaceAt(rules, index, { ...rule, when: { all: [] } }) },
      { ...config, rules: replaceAt(rules, index, { ...rule, handoff: null }) },
      { ...config, rules: replaceAt(rules, index, { ...rule, transition: { type: "intra_workflow", step_id: "build", label: "x" } }) },
      [config],
    ] as JsonValue[]);
    const draft = routeDraft(altered);

    check(draft.mode === "raw" && sameJson(JSON.parse(draft.raw) as JsonValue, altered), "unmodelled configs are kept as written");
  });
});

const EDITS = ["addRule", "removeRule", "rename", "addCondition", "removeCondition", "subject", "operator", "value", "match", "target", "session", "handoff", "fallback"] as const;

const TARGETS: readonly RouteTarget[] = [...STEP_TARGETS.map((id): RouteTarget => ({ kind: "step", id })), { kind: "workflow", id: "deploy" }];

function editCondition(tc: hegel.TestCase, edit: "subject" | "operator" | "value", condition: Condition): Condition {
  if (edit === "operator") return withOperator(condition, pick(tc, operatorsFor(condition)));

  if (edit === "value") {
    const typed = gs.sampledFrom(["", "1", "2.5", "x", "true", "epic", "pass"]);
    return { ...condition, values: takesList(condition.op) ? listOf(tc, typed) : [tc.draw(typed)] };
  }

  const subject = pick(tc, [...conditionSubjects(GRAPH), null]);
  return subject ? newCondition(subject) : newCondition({ ref: `${OUTPUT_PREFIX}${pick(tc, ["", "extra.score", "bad path"])}`, type: pick(tc, ["string", "number", "boolean"]) }, true);
}

function editDecision<D extends Decision>(tc: hegel.TestCase, edit: "target" | "session" | "handoff", decision: D): D {
  if (edit === "target") return withTarget(decision, pick(tc, TARGETS), GRAPH);
  if (edit === "handoff") return { ...decision, handoff: pick(tc, ["", "{}", '{"a":"{{ task.title }}"}', "[1]", "{oops"]) };

  const session = pick<SessionDirective | null>(tc, [null, { mode: "new" }, { mode: "resume" }, { mode: "fork", step_id: "build" }, { mode: "fork", step_id: "gate" }]);
  return { ...decision, session };
}

type RuleEdit = Exclude<(typeof EDITS)[number], "addRule" | "removeRule" | "fallback">;

function editConditions(tc: hegel.TestCase, edit: RuleEdit, conditions: Condition[]): Condition[] {
  const at = tc.draw(gs.integers({ minValue: 0, maxValue: conditions.length - 1 }));

  if (edit === "addCondition") return [...conditions, newCondition(pick(tc, conditionSubjects(GRAPH)))];
  if (edit === "removeCondition") return conditions.length > 1 ? removeAt(conditions, at) : conditions;
  if (edit !== "subject" && edit !== "operator" && edit !== "value") return conditions;

  return conditions.map((condition, index) => (index === at ? editCondition(tc, edit, condition) : condition));
}

function editRule(tc: hegel.TestCase, edit: RuleEdit, rule: RouteRule): RouteRule {
  if (edit === "rename") return { ...rule, id: pick(tc, ["retry", "", "-bad", "ok"]) };
  if (edit === "match") return { ...rule, match: rule.conditions.length > 1 ? pick(tc, ["all", "any"] as const) : rule.match };
  if (edit === "target" || edit === "session" || edit === "handoff") return editDecision(tc, edit, rule);

  return withConditions(rule, editConditions(tc, edit, rule.conditions));
}

function editRoute(tc: hegel.TestCase, draft: RouteDraft): RouteDraft {
  const { rules, fallback } = draft;
  const edit = pick(tc, EDITS);

  if (edit === "addRule" || rules.length === 0) return { ...draft, rules: [...rules, newRule(rules, GRAPH)] };
  if (edit === "fallback") return { ...draft, fallback: fallback ? editDecision(tc, pick(tc, ["target", "session", "handoff"] as const), fallback) : newDecision() };

  const index = tc.draw(gs.integers({ minValue: 0, maxValue: rules.length - 1 }));
  if (edit === "removeRule") return { ...draft, rules: removeAt(rules, index) };

  return { ...draft, rules: rules.map((rule, at) => (at === index ? editRule(tc, edit, rule) : rule)) };
}

function drawEdited(tc: hegel.TestCase): { draft: RouteDraft; transitions: string[] } {
  let draft = tc.draw(gs.booleans()) ? EMPTY_ROUTE : routeDraft(drawConfig(tc));
  if (draft.mode === "raw") draft = EMPTY_ROUTE;
  let transitions = connectTargets([], EMPTY_ROUTE, draft);

  const edits = tc.draw(gs.integers({ minValue: 0, maxValue: 12 }));
  for (let step = 0; step < edits; step += 1) {
    const next = editRoute(tc, draft);
    transitions = connectTargets(transitions, draft, next);
    draft = next;
  }

  return { draft, transitions };
}

test("adding a new session to a human input rule reports the session field", () => {
  const draft = routeDraft({
    version: 1,
    match_policy: "exactly_one",
    rules: [{
      id: "retry",
      when: { ref: "task.level", op: "eq", value: "epic" },
      transition: { type: "intra_workflow", step_id: "gate" },
    }],
    default: { transition: { type: "intra_workflow", step_id: "build" } },
  });
  const rules = draft.rules.map((rule) => ({ ...rule, session: { mode: "new" as const } }));
  const built = submitted({ ...draft, rules }, ["gate", "build"]);
  check("errors" in built && Boolean(built.errors["route.rules.0.session"]), "expected a session error on retry");
});

test("any sequence of edits submits either field errors or a config the contract accepts", () => {
  hegel.test((tc) => {
    const { draft, transitions } = drawEdited(tc);
    const built = submitted(draft, transitions);

    if ("errors" in built) {
      check(Object.keys(built.errors).length > 0, "a refused route names at least one field");
      check(!Object.values(built.errors).some((error) => error?.includes("next steps")), "picked destinations are always next steps");
      return;
    }

    check(built.value === null ? draft.rules.length === 0 : sacrumAccepts(built.value, contract(transitions)), `the contract must accept ${JSON.stringify(built.value)}`);
  });
});

test("picking a destination keeps a session only where it can be entered", () => {
  hegel.test((tc) => {
    const destination = pick(tc, STEP_TARGETS);
    const session = drawSession(tc, destination) as SessionDirective | null;
    const rule = { ...newRule([], GRAPH), target: { kind: "step" as const, id: destination }, session };

    const target = pick(tc, TARGETS);
    const moved = withTarget(rule, target, GRAPH);
    const named = target.kind === "step" || Boolean(session?.step_id);
    const errors = submitted({ ...EMPTY_ROUTE, rules: [moved] }, STEP_TARGETS);

    check(moved.target === target, "the destination is the picked one");
    check(moved.session === null || same(moved.session, session), "a session is kept whole or dropped");
    check(!named || !("errors" in errors && errors.errors["route.rules.0.session"]), "a new destination never leaves a session it can't enter");
  });
});

test("switching to JSON and back never loses an edit", () => {
  hegel.test((tc) => {
    const { draft } = drawEdited(tc);
    const raw = switchRouteMode(draft);
    if ("error" in raw) {
      check([...draft.rules, draft.fallback].some((decision) => ["[1]", "{oops"].includes(decision?.handoff ?? "")), "only unreadable handoffs hold the builder open");
      return;
    }

    const back = switchRouteMode(raw);
    check(!("error" in back) && back.mode === "builder", "the toggle always returns to the builder");
    check(!("error" in back) && JSON.stringify([back.rules, back.fallback]) === JSON.stringify([draft.rules, draft.fallback]), "every rule is unchanged");
  });
});

test("Sacrum's route paths land on the card and field they name", () => {
  hegel.test((tc) => {
    const index = tc.draw(gs.integers({ minValue: 0, maxValue: 12 }));
    const at = tc.draw(gs.integers({ minValue: 0, maxValue: 4 }));
    const [path, field] = pick(tc, [
      [`$.rules[${String(index)}].when`, `route.rules.${String(index)}`],
      [`$.rules[${String(index)}].when.value`, `route.rules.${String(index)}.conditions.0`],
      [`$.rules[${String(index)}].when.any[${String(at)}].ref`, `route.rules.${String(index)}.conditions.${String(at)}`],
      [`$.rules[${String(index)}].id`, `route.rules.${String(index)}.id`],
      [`$.rules[${String(index)}].transition.step_id`, `route.rules.${String(index)}.target`],
      [`$.rules[${String(index)}].session.step_id`, `route.rules.${String(index)}.session`],
      [`$.rules[${String(index)}].handoff.a`, `route.rules.${String(index)}.handoff`],
      ["$.default", "route.default"],
      ["$.default.transition.workflow_id", "route.default.target"],
      ["$.rules", "route_config"],
      ["$.predecessors[a-b].output_schema", "route_config"],
    ] as const);
    const message = `${pick(tc, ["", "Invalid input: ", "Invalid input: route_config: "])}${path}: is wrong`;

    check(serverErrorField(message, { type: "route", route: EMPTY_ROUTE, transitions: [] }) === field, `${message} must map to ${field}`);
    check(serverErrorField(message, { type: "route", route: { ...EMPTY_ROUTE, mode: "raw" }, transitions: [] }) === "route_config", "JSON mode has a single field");
  });
});
