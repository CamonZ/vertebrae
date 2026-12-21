import type { JsonValue } from "../../bindings";
import { isObject, isString, type JsonObject } from "./jsonObjects";
import { TASK_LEVELS } from "./routeDraft";

export interface ContractGraph {
  transitions: readonly string[];
  workflows: readonly string[];
  runtimes: Partial<Record<string, string>>;
}

const LISTS = ["in", "contains_any", "contains_all"];
const EQUALITY = ["eq", "neq", "in"];
const ORDER = ["lt", "lte", "gt", "gte"];
const TAGS = ["contains", "contains_any", "contains_all"];

const OUTPUT_REF = /^previous_output(\.[A-Za-z0-9_-]+)+$/;
const OPEN_REFS = /task\.tags|step_visit_count|review\.risk|blocked/;
const RULE_ID = /^[A-Za-z0-9][A-Za-z0-9._-]*$/;

const hasExactly = (value: JsonObject, required: readonly string[], optional: readonly string[] = []): boolean =>
  required.every((key) => key in value) && Object.keys(value).every((key) => required.includes(key) || optional.includes(key));

const isCount = (item: JsonValue): boolean => typeof item === "number" && Number.isInteger(item) && item > 0;
const isTag = (item: JsonValue): boolean => isString(item) && item !== "";
const isLevel = (item: JsonValue): boolean => isString(item) && TASK_LEVELS.includes(item);
const isScalar = (item: JsonValue): boolean => ["string", "number", "boolean"].includes(typeof item);

interface Reference {
  ops: readonly string[];
  accepts: (item: JsonValue, op: string) => boolean;
}

const REFERENCES: Partial<Record<string, Reference>> = {
  "task.level": { ops: EQUALITY, accepts: isLevel },
  "task.tags": { ops: TAGS, accepts: isTag },
  "execution.step_visit_count": { ops: [...EQUALITY, ...ORDER], accepts: isCount },
};

const OUTPUT: Reference = {
  ops: [...EQUALITY, ...ORDER],
  accepts: (item, op) => (ORDER.includes(op) ? typeof item === "number" : isScalar(item)),
};

const referenceFor = (ref: string): Reference | undefined => REFERENCES[ref] ?? (OUTPUT_REF.test(ref) ? OUTPUT : undefined);

function operandsOf(op: string, value: JsonValue | undefined): JsonValue[] {
  if (!LISTS.includes(op)) return [value ?? null];
  return Array.isArray(value) ? value : [];
}

function acceptsPredicate({ ref, op, value }: JsonObject): boolean {
  if (!isString(ref) || !isString(op)) return false;

  const reference = referenceFor(ref);
  const items = operandsOf(op, value);
  if (!reference?.ops.includes(op) || items.length === 0) return false;

  return new Set(items).size === items.length && items.every((item) => reference.accepts(item, op));
}

function acceptsExpression(value: JsonValue | undefined): boolean {
  if (!isObject(value)) return false;
  if (hasExactly(value, ["ref", "op", "value"])) return acceptsPredicate(value);

  const [key = ""] = Object.keys(value);
  const listed = value[key];
  return hasExactly(value, [key]) && ["all", "any"].includes(key) && Array.isArray(listed) && listed.length > 0 && listed.every(acceptsExpression);
}

function acceptsSource(source: JsonValue | undefined, destination: string | null, { runtimes }: ContractGraph): boolean {
  if (!isString(source) || runtimes[source] === undefined) return false;
  return destination === null || runtimes[source] === runtimes[destination];
}

function acceptsSession(value: JsonValue, destination: string | null, graph: ContractGraph): boolean {
  if (!isObject(value) || !hasExactly(value, ["mode"], ["step_id"])) return false;
  if (destination !== null && !graph.runtimes[destination]) return false;
  if (value.mode === "new") return !("step_id" in value);

  return acceptsSource(value.step_id ?? destination ?? undefined, destination, graph);
}

function destinationOf(transition: JsonValue | undefined, { transitions, workflows }: ContractGraph): string | null | undefined {
  if (!isObject(transition)) return undefined;

  const { type, step_id: step, workflow_id: workflow } = transition;
  if (type === "intra_workflow" && isString(step) && transitions.includes(step) && hasExactly(transition, ["type", "step_id"])) return step;

  const enters = type === "inter_workflow" && isString(workflow) && workflows.includes(workflow) && hasExactly(transition, ["type", "workflow_id"]);
  return enters ? null : undefined;
}

function acceptsDecision(value: JsonObject, graph: ContractGraph): boolean {
  const destination = destinationOf(value.transition, graph);
  if (destination === undefined || ("handoff" in value && !isObject(value.handoff))) return false;

  return !("session" in value) || acceptsSession(value.session ?? null, destination, graph);
}

const acceptsRule = (rule: JsonObject, graph: ContractGraph): boolean =>
  hasExactly(rule, ["id", "when", "transition"], ["handoff", "session"])
  && isString(rule.id) && RULE_ID.test(rule.id)
  && acceptsExpression(rule.when) && acceptsDecision(rule, graph);

function acceptsFallback(fallback: JsonValue | undefined, rules: readonly JsonObject[], graph: ContractGraph): boolean {
  if (fallback === undefined) return !rules.some((rule) => OPEN_REFS.test(JSON.stringify(rule.when)));
  return isObject(fallback) && hasExactly(fallback, ["transition"], ["handoff", "session"]) && acceptsDecision(fallback, graph);
}

const isEnvelope = (config: JsonObject): boolean =>
  hasExactly(config, ["version", "match_policy", "rules"], ["default"]) && sameHeader(config);

const sameHeader = ({ version, match_policy: policy }: JsonObject): boolean => version === 1 && policy === "exactly_one";

export function sacrumAccepts(config: JsonObject, graph: ContractGraph): boolean {
  const { rules } = config;
  if (!isEnvelope(config) || !Array.isArray(rules) || rules.length === 0 || !rules.every(isObject)) return false;

  return new Set(rules.map((rule) => rule.id)).size === rules.length
    && rules.every((rule) => acceptsRule(rule, graph))
    && acceptsFallback(config.default, rules, graph);
}
