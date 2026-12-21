import type { JsonValue, SessionDirective } from "../../bindings";
import { isObject, isString, sameJson, type JsonObject } from "./jsonObjects";
import {
  EMPTY_ROUTE,
  OPERATORS,
  takesList,
  type Condition,
  type Decision,
  type Operator,
  type RouteDraft,
  type RouteErrors,
  type RouteProgram,
  type RouteRule,
  type RouteTarget,
} from "./routeDraft";
import { graphErrors, handoffError, needsFallback, ruleErrors } from "./routeErrors";
import type { StepGraph } from "./stepGraph";
import type { ValueType } from "./stepOutputs";

const VALUE_READERS: Record<ValueType, (text: string) => JsonValue> = {
  string: (text) => text,
  number: Number,
  boolean: (text) => text === "true",
};

function predicateJson({ ref, op, type, values }: Condition): JsonObject {
  const operands = values.map(VALUE_READERS[type]);
  return { ref, op, value: takesList(op) ? operands : operands[0] ?? null };
}

const transitionJson = ({ kind, id }: RouteTarget): JsonObject =>
  kind === "step" ? { type: "intra_workflow", step_id: id } : { type: "inter_workflow", workflow_id: id };

const decisionJson = ({ target, session, handoff }: Decision): JsonObject => ({
  transition: target && transitionJson(target),
  ...(handoff.trim() !== "" && { handoff: JSON.parse(handoff) as JsonValue }),
  ...(session && { session: session as unknown as JsonValue }),
});

function ruleJson(rule: RouteRule): JsonObject {
  const predicates = rule.conditions.map(predicateJson);
  return { id: rule.id, when: rule.match ? { [rule.match]: predicates } : predicates[0] ?? null, ...decisionJson(rule) };
}

function routeJson({ rules, fallback }: RouteProgram): JsonObject | null {
  if (rules.length === 0 && !fallback) return null;

  return {
    version: 1,
    match_policy: "exactly_one",
    rules: rules.map(ruleJson),
    ...(fallback && { default: decisionJson(fallback) }),
  };
}

function routeText(program: RouteProgram): string {
  const value = routeJson(program);
  return value ? JSON.stringify(value, null, 2) : "";
}

const isOperator = (value: JsonValue | undefined): value is Operator =>
  isString(value) && (OPERATORS as readonly string[]).includes(value);

const isValueType = (type: string): type is ValueType => type === "string" || type === "number" || type === "boolean";

function readCondition(value: JsonValue | undefined): Condition | null {
  if (!isObject(value) || !isString(value.ref) || !isOperator(value.op)) return null;

  const operands = takesList(value.op) && Array.isArray(value.value) ? value.value : [value.value];
  const type = typeof operands[0];
  if (!isValueType(type)) return null;

  return { ref: value.ref, op: value.op, type, values: operands.map(String), custom: false };
}

function readConditions(when: JsonValue | undefined): Pick<RouteRule, "match" | "conditions"> | null {
  if (!isObject(when)) return null;

  const match = (["all", "any"] as const).find((key) => key in when) ?? null;
  const predicates = match ? when[match] : [when];
  if (!Array.isArray(predicates)) return null;

  const conditions = predicates.map(readCondition).filter((condition) => condition !== null);
  return conditions.length === predicates.length ? { match, conditions } : null;
}

function readTarget(transition: JsonValue | undefined): RouteTarget | null {
  if (!isObject(transition)) return null;
  if (isString(transition.step_id)) return { kind: "step", id: transition.step_id };

  return isString(transition.workflow_id) ? { kind: "workflow", id: transition.workflow_id } : null;
}

const readDecision = (value: JsonObject): Decision => ({
  target: readTarget(value.transition),
  session: isObject(value.session) ? (value.session as unknown as SessionDirective) : null,
  handoff: "handoff" in value ? JSON.stringify(value.handoff, null, 2) : "",
});

function readRule(value: JsonValue): RouteRule | null {
  if (!isObject(value) || !isString(value.id)) return null;

  const conditions = readConditions(value.when);
  return conditions && { id: value.id, ...conditions, ...readDecision(value) };
}

function readRoute(value: JsonValue): RouteProgram | null {
  if (!isObject(value) || !Array.isArray(value.rules)) return null;

  const rules = value.rules.map(readRule).filter((rule) => rule !== null);
  const program = { rules, fallback: isObject(value.default) ? readDecision(value.default) : null };

  return Object.keys(ruleErrors(program)).length === 0 && sameJson(routeJson(program), value) ? program : null;
}

const UNMODELLED = "The builder can't show this config, for example nested or negated conditions; keep editing it as JSON";

function parseRaw(raw: string): { value: JsonObject | null } | { error: string } {
  if (raw.trim() === "") return { value: null };

  try {
    const value = JSON.parse(raw) as JsonValue;
    return isObject(value) ? { value } : { error: "Route config must be a JSON object" };
  } catch {
    return { error: "Route config must be valid JSON" };
  }
}

export function routeDraft(value: JsonValue | null | undefined): RouteDraft {
  if (value === null || value === undefined) return EMPTY_ROUTE;

  const raw = JSON.stringify(value, null, 2);
  const program = readRoute(value);
  return program ? { mode: "builder", ...program, raw } : { mode: "raw", rules: [], fallback: null, raw };
}

export function switchRouteMode(draft: RouteDraft): RouteDraft | { error: string } {
  const unreadable = [...draft.rules, ...(draft.fallback ? [draft.fallback] : [])].some((decision) => handoffError(decision.handoff));

  if (draft.mode === "builder") {
    return unreadable ? { error: "Fix the handoff JSON before switching" } : { ...draft, mode: "raw", raw: routeText(draft) };
  }

  if (!unreadable && draft.raw === routeText(draft)) return { ...draft, mode: "builder" };

  const parsed = parseRaw(draft.raw);
  if ("error" in parsed) return parsed;
  if (!parsed.value) return EMPTY_ROUTE;

  const program = readRoute(parsed.value);
  return program ? { ...draft, mode: "builder", ...program } : { error: UNMODELLED };
}

export function routeValue(draft: RouteDraft, transitions: readonly string[], graph: StepGraph): { value: JsonObject | null } | { errors: RouteErrors } {
  if (draft.mode === "raw") {
    const parsed = parseRaw(draft.raw);
    return "error" in parsed ? { errors: { route_config: parsed.error } } : parsed;
  }

  const errors: RouteErrors = {
    ...(!draft.fallback && needsFallback(draft.rules, graph) && { "route.default": "These rules can miss a value; add a fallback" }),
    ...graphErrors(draft, transitions, graph),
    ...ruleErrors(draft),
  };

  return Object.keys(errors).length > 0 ? { errors } : { value: routeJson(draft) };
}
