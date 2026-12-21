import type { SessionDirective } from "../../bindings";
import { nextName } from "./listItems";
import { conversationSources, holdsConversation, type StepGraph } from "./stepGraph";
import type { OutputField, ValueType } from "./stepOutputs";

export const OPERATORS = ["eq", "neq", "in", "lt", "lte", "gt", "gte", "contains", "contains_any", "contains_all"] as const;

export type Operator = (typeof OPERATORS)[number];

export const OPERATOR_LABELS: Record<Operator, string> = {
  eq: "is",
  neq: "is not",
  in: "is one of",
  lt: "is less than",
  lte: "is at most",
  gt: "is more than",
  gte: "is at least",
  contains: "include",
  contains_any: "include any of",
  contains_all: "include all of",
};

export interface Condition {
  ref: string;
  op: Operator;
  type: ValueType;
  values: string[];
  custom: boolean;
}

export type RouteTarget = { kind: "step" | "workflow"; id: string };

export interface Decision {
  target: RouteTarget | null;
  session: SessionDirective | null;
  handoff: string;
}

export interface RouteRule extends Decision {
  id: string;
  match: "all" | "any" | null;
  conditions: Condition[];
}

export interface RouteProgram {
  rules: RouteRule[];
  fallback: Decision | null;
}

export interface RouteDraft extends RouteProgram {
  mode: "builder" | "raw";
  raw: string;
}

export type DecisionField = "target" | "session" | "handoff";

export type RulePath = `route.rules.${string}`;

export type DecisionPath = "route.default" | RulePath;

export const rulePath = (index: number): RulePath => `route.rules.${String(index)}`;

export const conditionPath = (index: number, at: number): RulePath => `${rulePath(index)}.conditions.${String(at)}`;

export type RouteField =
  | "route_config"
  | "route.default"
  | `route.default.${DecisionField}`
  | RulePath;

export type RouteErrors = Partial<Record<RouteField, string>>;

export const TASK_LEVELS = ["epic", "ticket", "task"];

export const LEVEL_REF = "task.level";
export const TAGS_REF = "task.tags";
export const VISITS_REF = "execution.step_visit_count";
export const OUTPUT_PREFIX = "previous_output.";

const TAG_OPERATORS: readonly Operator[] = ["contains", "contains_any", "contains_all"];
const EQUALITY_OPERATORS: readonly Operator[] = ["eq", "neq", "in"];
const NUMBER_OPERATORS: readonly Operator[] = ["eq", "neq", "lt", "lte", "gt", "gte", "in"];
const LIST_OPERATORS: ReadonlySet<Operator> = new Set(["in", "contains_any", "contains_all"]);

export const takesList = (op: Operator): boolean => LIST_OPERATORS.has(op);

export interface Subject {
  ref: string;
  label: string;
  type: ValueType;
  options: string[] | null;
}

const TASK_SUBJECTS: readonly Subject[] = [
  { ref: LEVEL_REF, label: "Task level", type: "string", options: TASK_LEVELS },
  { ref: TAGS_REF, label: "Task tags", type: "string", options: null },
  { ref: VISITS_REF, label: "Visits to this step", type: "number", options: null },
];

const outputSubject = ({ path, type, options }: OutputField): Subject => ({ ref: `${OUTPUT_PREFIX}${path}`, label: path, type, options });

export const conditionSubjects = (graph: StepGraph): Subject[] => [...graph.inputs.map(outputSubject), ...TASK_SUBJECTS];

export function operatorsFor({ ref, type }: Pick<Condition, "ref" | "type">): readonly Operator[] {
  if (ref === TAGS_REF) return TAG_OPERATORS;
  return type === "number" ? NUMBER_OPERATORS : EQUALITY_OPERATORS;
}

export const newCondition = ({ ref, type }: Pick<Subject, "ref" | "type">, custom = false): Condition => ({
  ref,
  type,
  custom,
  op: operatorsFor({ ref, type })[0] ?? "eq",
  values: [],
});

export const withOperator = (condition: Condition, op: Operator): Condition => ({
  ...condition,
  op,
  values: takesList(op) ? condition.values.filter((value) => value !== "") : condition.values.slice(0, 1),
});

export const newDecision = (): Decision => ({ target: null, session: null, handoff: "" });

export const firstCondition = (graph: StepGraph): Condition => newCondition(conditionSubjects(graph)[0] ?? { ref: LEVEL_REF, type: "string" });

export const newRule = (rules: readonly RouteRule[], graph: StepGraph): RouteRule => ({
  ...newDecision(),
  id: nextName("rule-", rules.map((rule) => rule.id)),
  match: null,
  conditions: [firstCondition(graph)],
});

export const withConditions = (rule: RouteRule, conditions: Condition[]): RouteRule => ({
  ...rule,
  conditions,
  match: rule.match ?? (conditions.length > 1 ? "all" : null),
});

export function withTarget<D extends Decision>(decision: D, target: RouteTarget, graph: StepGraph): D {
  const { session } = decision;
  const enters = target.kind === "workflow" || holdsConversation(graph, target.id);
  const reachable = target.kind === "workflow" || !session?.step_id || session.step_id === target.id
    || conversationSources(graph, target.id).some((step) => step.id === session.step_id);

  return { ...decision, target, session: enters && reachable ? session : null };
}

export const EMPTY_ROUTE: RouteDraft = { mode: "builder", rules: [], fallback: null, raw: "" };

const stepTargets = ({ rules, fallback }: RouteProgram): string[] =>
  [...rules, ...(fallback ? [fallback] : [])].flatMap(({ target }) => (target?.kind === "step" ? [target.id] : []));

export function connectTargets(transitions: readonly string[], before: RouteDraft, after: RouteDraft): string[] {
  const known = new Set([...transitions, ...stepTargets(before)]);

  return [...new Set([...transitions, ...stepTargets(after).filter((id) => !known.has(id))])];
}
