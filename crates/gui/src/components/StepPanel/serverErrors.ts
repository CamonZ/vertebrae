import type { StepType } from "../../bindings";
import type { StepField } from "./stepDraft";

const SERVER_FIELDS: readonly (readonly [string, (type: StepType) => StepField])[] = [
  ...(["fallback_model", "codex_model_provider", "reasoning_effort", "speed_tier", "personality", "verbosity", "system_prompt", "append_system_prompt", "permission_mode", "max_budget_usd", "json_schema", "allowed_tools", "disallowed_tools", "mcp_config", "plugin_dirs", "tools", "agents"] as const).map(
    (key) => [key, () => `agent_config.${key}` as StepField] as const,
  ),
  ["provider", (type) => (type === "structured_inference" ? "provider" : "agent_config.provider")],
  ["model", (type) => (type === "structured_inference" ? "model" : "agent_config.model")],
  ["persistence_options", () => "persistence"],
  ["logical_name", () => "persistence"],
  ["output_schema", () => "output_schema"],
  ["route_config", () => "route_config"],
  ["questions", () => "questions"],
  ["script", () => "script"],
  ["context", () => "context"],
  ["state", () => "state"],
  ["prompt", () => "prompt"],
  ["transitions_to", () => "transitions"],
  ["name", () => "name"],
];

export function serverFieldMessage(message: string): string {
  const detail = /^[$\w.[\]]+:\s*(\S.*)$/s.exec(message)?.[1];

  return detail ? `This field ${detail}` : message;
}

export function serverErrorField(message: string, type: StepType): StepField | null {
  const match = SERVER_FIELDS.find(([token]) => new RegExp(`(?<![a-z_])${token}(?![a-z_])`).test(message));

  return match ? match[1](type) : null;
}
