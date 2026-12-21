import type { StepType } from "../../bindings";
import { conditionPath, rulePath, type DecisionField } from "./routeDraft";
import type { StepDraft, StepField } from "./stepDraft";

type ErrorDraft = Pick<StepDraft, "type" | "route" | "transitions">;

const SERVER_FIELDS: readonly (readonly [string, (type: StepType) => StepField])[] = [
  ...(["fallback_model", "codex_model_provider", "reasoning_effort", "speed_tier", "personality", "verbosity", "system_prompt", "append_system_prompt", "permission_mode", "max_budget_usd", "json_schema", "allowed_tools", "disallowed_tools", "mcp_config", "plugin_dirs", "tools", "agents"] as const).map(
    (key) => [key, () => `agent_config.${key}` as StepField] as const,
  ),
  ["provider", (type) => (type === "structured_inference" ? "provider" : "agent_config.provider")],
  ["model", (type) => (type === "structured_inference" ? "model" : "agent_config.model")],
  ["persistence_options", () => "persistence"],
  ["logical_name", () => "persistence"],
  ["output_schema", () => "output_schema"],
  ["questions", () => "questions"],
  ["question", () => "question"],
  ["artifact", () => "artifact"],
  ["role", () => "role"],
  ["script", () => "script"],
  ["context", () => "context"],
  ["state", () => "state"],
  ["prompt", () => "prompt"],
  ["transitions_to", () => "transitions"],
  ["name", () => "name"],
];

const PATH_PREFIX = /^(?:Invalid input|step transition \S+ -> \S+ [$\w.[\]-]+|[$\w.[\]-]+):\s*(\S.*)$/s;

function withoutPaths(message: string): string {
  const detail = PATH_PREFIX.exec(message)?.[1];
  return detail ? withoutPaths(detail) : message;
}

const CLIENT_CONTEXT = / \(path: [\w.]+\)(?: \(extensions: .*\))?$/s;

const PREDICATE = /^(?:is|are|must|overlaps|does|do|can|cannot|can't|has|have|needs|should|requires)\b/;

const RULE = /^route\.rules\.\d+$/;
const CONDITION = /^route\.rules\.\d+\.conditions\.\d+$/;

function subjectOf(field: StepField): string {
  if (RULE.test(field)) return "This rule";
  return CONDITION.test(field) ? "This condition" : "This field";
}

const capitalised = (text: string): string => text.charAt(0).toUpperCase() + text.slice(1);

export function serverFieldMessage(message: string, field: StepField): string {
  const reason = message.replace(CLIENT_CONTEXT, "");
  const detail = withoutPaths(reason);

  if (detail === reason) return reason;
  return PREDICATE.test(detail) ? `${subjectOf(field)} ${detail}` : capitalised(detail);
}

const DECISION_FIELDS: Partial<Record<string, DecisionField>> = { transition: "target", session: "session", handoff: "handoff" };

function ruleField(index: number, path: string): StepField {
  const [field = ""] = path.split(".");
  const decision = DECISION_FIELDS[field];

  if (decision) return `${rulePath(index)}.${decision}`;
  if (field === "id") return `${rulePath(index)}.id`;

  const listed = /^when\.(?:all|any)\[(\d+)\]/.exec(path)?.[1];
  if (listed) return conditionPath(index, Number(listed));

  return /^when\.(?:ref|op|value)$/.test(path) ? conditionPath(index, 0) : rulePath(index);
}

function routeField(message: string, draft: ErrorDraft): StepField | null {
  if (!/\$\.|route_config/.test(message)) return null;
  if (draft.route.mode === "raw") return "route_config";

  const [inRule, index, path = ""] = /\$\.rules\[(\d+)\]\.?([\w.[\]-]*)/.exec(message) ?? [];
  if (inRule) return ruleField(Number(index), path);

  const [inFallback, field = ""] = /\$\.default(?:\.(\w+))?/.exec(message) ?? [];
  if (!inFallback) return "route_config";

  const decision = DECISION_FIELDS[field];
  return decision ? `route.default.${decision}` : "route.default";
}

function sessionField(message: string, draft: ErrorDraft): StepField | null {
  if (!/\$\.session\b|config\.session\b/.test(message)) return null;
  if (draft.type === "wait_children") return "session";

  const target = draft.transitions.find((id) => message.includes(id));
  return target ? `transition_sessions.${target}` : null;
}

export function serverErrorField(message: string, draft: ErrorDraft): StepField | null {
  const routed = draft.type === "route" ? routeField(message, draft) : sessionField(message, draft);
  if (routed) return routed;

  const match = SERVER_FIELDS.find(([token]) => new RegExp(`(?<![a-z_])${token}(?![a-z_])`).test(message));
  return match ? match[1](draft.type) : null;
}
