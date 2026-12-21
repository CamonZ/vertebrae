import type { JsonValue } from "../../bindings";
import { isObject } from "./jsonObjects";
import {
  conditionPath,
  LEVEL_REF,
  operatorsFor,
  OUTPUT_PREFIX,
  rulePath,
  TAGS_REF,
  takesList,
  TASK_LEVELS,
  VISITS_REF,
  type Condition,
  type Decision,
  type DecisionPath,
  type RouteErrors,
  type RouteField,
  type RouteProgram,
  type RouteRule,
  type RouteTarget,
} from "./routeDraft";
import { sessionError, stepById, type StepGraph } from "./stepGraph";
import { isOutputPath } from "./stepOutputs";

const RULE_ID = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

function idError(rule: RouteRule, rules: readonly RouteRule[]): string | null {
  if (rule.id === "") return "Name the rule";
  if (!RULE_ID.test(rule.id)) return "Use letters, digits, dots, underscores or hyphens";

  return rules.some((other) => other !== rule && other.id === rule.id) ? "Another rule has this name" : null;
}

function operandError({ ref, type }: Condition, value: string): string | null {
  if (value.trim() === "") return "Add a value";
  if (type === "number" && !Number.isFinite(Number(value))) return `“${value}” isn't a number`;
  if (ref === VISITS_REF && !(Number.isInteger(Number(value)) && Number(value) > 0)) return "Visits must be a whole number above 0";
  if (ref === LEVEL_REF && !TASK_LEVELS.includes(value)) return `“${value}” isn't a task level`;

  return null;
}

function conditionError(condition: Condition): string | null {
  const { ref, op, values } = condition;

  if (ref.startsWith(OUTPUT_PREFIX) && !isOutputPath(ref.slice(OUTPUT_PREFIX.length))) return "Name the output field, for example review.risk";
  if (!operatorsFor(condition).includes(op)) return "This comparison doesn't fit the value";
  if (values.length === 0) return takesList(op) ? "Add at least one value" : "Add a value";
  if (new Set(values).size !== values.length) return "List each value once";

  return values.map((value) => operandError(condition, value)).find((error) => error !== null) ?? null;
}

export function handoffError(handoff: string): string | null {
  if (handoff.trim() === "") return null;

  try {
    return isObject(JSON.parse(handoff) as JsonValue) ? null : "Handoff must be a JSON object";
  } catch {
    return "Handoff must be valid JSON";
  }
}

const present = (entries: [RouteField, string | null][]): RouteErrors =>
  Object.fromEntries(entries.filter((entry): entry is [RouteField, string] => entry[1] !== null));

const decisionErrors = (path: DecisionPath, decision: Decision): [RouteField, string | null][] => [
  [`${path}.target`, decision.target ? null : "Pick where to go"],
  [`${path}.handoff`, handoffError(decision.handoff)],
];

export function ruleErrors({ rules, fallback }: RouteProgram): RouteErrors {
  const entries = rules.flatMap((rule, index): [RouteField, string | null][] => [
    [`${rulePath(index)}.id`, idError(rule, rules)],
    ...rule.conditions.map((condition, at): [RouteField, string | null] => [conditionPath(index, at), conditionError(condition)]),
    [rulePath(index), rule.conditions.length === 0 ? "Add at least one condition" : null],
    ...decisionErrors(rulePath(index), rule),
  ]);

  return present([
    ...entries,
    ["route_config", fallback && rules.length === 0 ? "Add a rule before the fallback" : null],
    ...(fallback ? decisionErrors("route.default", fallback) : []),
  ]);
}

function targetError(target: RouteTarget | null, transitions: readonly string[], graph: StepGraph): string | null {
  if (!target) return "Pick where to go";
  if (target.kind === "workflow") return graph.workflows.some((workflow) => workflow.id === target.id) ? null : "This workflow has no transition to that workflow";
  if (transitions.includes(target.id)) return null;

  return `Add “${stepById(graph, target.id)?.name ?? target.id}” to the next steps`;
}

export function graphErrors({ rules, fallback }: RouteProgram, transitions: readonly string[], graph: StepGraph): RouteErrors {
  const check = (path: DecisionPath, { target, session }: Decision): [RouteField, string | null][] => [
    [`${path}.target`, targetError(target, transitions, graph)],
    [`${path}.session`, target && sessionError(graph, session, target.kind === "step" ? target.id : null)],
  ];

  return present([
    ...rules.flatMap((rule, index) => check(rulePath(index), rule)),
    ...(fallback ? check("route.default", fallback) : []),
  ]);
}

const isOpen = ({ ref }: Condition, graph: StepGraph): boolean => {
  if (ref === TAGS_REF || ref === VISITS_REF) return true;

  const field = graph.inputs.find((input) => `${OUTPUT_PREFIX}${input.path}` === ref);
  return field !== undefined && !(field.required && field.options);
};

export const needsFallback = (rules: readonly RouteRule[], graph: StepGraph): boolean =>
  rules.some((rule) => rule.conditions.some((condition) => isOpen(condition, graph)));
