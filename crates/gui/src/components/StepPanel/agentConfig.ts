import type { AgentConfig, JsonValue, StepHarness } from "../../bindings";
import { STEP_REASONING_EFFORTS } from "../WorkflowAtlas/inspector/stepHarnessOptions";

const TEXT_KEYS = [
  "provider",
  "model",
  "fallback_model",
  "codex_model_provider",
  "reasoning_effort",
  "speed_tier",
  "personality",
  "verbosity",
  "system_prompt",
  "append_system_prompt",
  "permission_mode",
  "max_budget_usd",
  "agents",
  "json_schema",
] as const;

const LIST_KEYS = ["tools", "allowed_tools", "disallowed_tools", "mcp_config", "plugin_dirs"] as const;

type TextKey = (typeof TEXT_KEYS)[number];
type ListKey = (typeof LIST_KEYS)[number];

export type AgentConfigKey = TextKey | ListKey;

export type AgentConfigDraft = Record<TextKey, string> & Record<ListKey, string[]>;

export type AgentConfigErrors = Partial<Record<AgentConfigKey, string>>;

const JSON_KEYS: ReadonlySet<AgentConfigKey> = new Set(["agents", "json_schema"]);

const PROMPT_KEYS: ReadonlySet<AgentConfigKey> = new Set(["system_prompt", "append_system_prompt"]);

const AGENT_HARNESS_KEYS = [
  "provider",
  "model",
  "fallback_model",
  "reasoning_effort",
  "speed_tier",
  "personality",
  "system_prompt",
  "append_system_prompt",
  "agents",
  "tools",
  "allowed_tools",
  "disallowed_tools",
  "permission_mode",
  "max_budget_usd",
  "mcp_config",
  "plugin_dirs",
  "json_schema",
] as const satisfies readonly AgentConfigKey[];

export const HARNESS_AGENT_KEYS = {
  claude: AGENT_HARNESS_KEYS,
  codex: [...AGENT_HARNESS_KEYS, "codex_model_provider", "verbosity"],
  acp: ["provider", "model", "reasoning_effort", "json_schema"],
  typesafe: ["provider", "model"],
} satisfies Record<StepHarness, readonly AgentConfigKey[]>;

export const AGENT_CONFIG_LABELS: Record<AgentConfigKey, string> = {
  provider: "Provider",
  model: "Model",
  fallback_model: "Fallback model",
  codex_model_provider: "Codex model provider",
  reasoning_effort: "Reasoning effort",
  speed_tier: "Speed",
  personality: "Personality",
  verbosity: "Verbosity",
  system_prompt: "System prompt",
  append_system_prompt: "Appended system prompt",
  permission_mode: "Permission mode",
  max_budget_usd: "Budget (USD)",
  agents: "Subagents",
  json_schema: "Response JSON schema",
  tools: "Tools",
  allowed_tools: "Allowed tools",
  disallowed_tools: "Disallowed tools",
  mcp_config: "MCP configs",
  plugin_dirs: "Plugin directories",
};

export const EMPTY_AGENT_CONFIG: AgentConfigDraft = {
  ...(Object.fromEntries(TEXT_KEYS.map((key) => [key, ""])) as Record<TextKey, string>),
  ...(Object.fromEntries(LIST_KEYS.map((key) => [key, []])) as unknown as Record<ListKey, string[]>),
};

const isListKey = (key: AgentConfigKey): key is ListKey => (LIST_KEYS as readonly string[]).includes(key);

export const supportsAgentKey = (harness: StepHarness | null, key: AgentConfigKey): boolean =>
  harness !== null && (HARNESS_AGENT_KEYS[harness] as readonly AgentConfigKey[]).includes(key);

function textOf(value: JsonValue | undefined): string {
  if (value === null || value === undefined) return "";
  if (typeof value === "string") return value;
  if (typeof value === "number") return String(value);

  return JSON.stringify(value, null, 2);
}

export function agentConfigDraft(config: AgentConfig | null | undefined): AgentConfigDraft {
  const source = (config ?? {}) as Record<string, JsonValue | undefined>;
  const lists = Object.fromEntries(LIST_KEYS.map((key) => [key, (source[key] as string[] | undefined) ?? []]));
  const texts = Object.fromEntries(TEXT_KEYS.map((key) => [key, textOf(source[key])]));

  return { ...texts, ...lists } as AgentConfigDraft;
}

export function droppedAgentKeys(draft: AgentConfigDraft, harness: StepHarness | null): AgentConfigKey[] {
  const keys = [...TEXT_KEYS, ...LIST_KEYS] as AgentConfigKey[];

  return keys.filter((key) => !supportsAgentKey(harness, key) && (isListKey(key) ? draft[key].length > 0 : draft[key].trim() !== ""));
}

function parseValue(key: TextKey, raw: string): { value: JsonValue } | { error: string } {
  if (JSON_KEYS.has(key)) {
    try {
      return { value: JSON.parse(raw) as JsonValue };
    } catch {
      return { error: `${AGENT_CONFIG_LABELS[key]} must be valid JSON` };
    }
  }

  if (key === "max_budget_usd") {
    const budget = Number(raw);
    return Number.isFinite(budget) && budget >= 0 ? { value: budget } : { error: "Budget must be a positive number" };
  }

  return { value: PROMPT_KEYS.has(key) ? raw : raw.trim() };
}

export function buildAgentConfig(
  draft: AgentConfigDraft,
  harness: StepHarness,
): { config: AgentConfig; errors: AgentConfigErrors } {
  const config: Record<string, JsonValue> = {};
  const errors: AgentConfigErrors = {};
  const efforts: readonly string[] = STEP_REASONING_EFFORTS[harness];

  for (const key of HARNESS_AGENT_KEYS[harness] as readonly AgentConfigKey[]) {
    if (isListKey(key)) {
      if (draft[key].length > 0) config[key] = draft[key];
      continue;
    }

    if (draft[key].trim() === "") continue;
    if (key === "reasoning_effort" && !efforts.includes(draft[key])) continue;

    const parsed = parseValue(key, draft[key]);
    if ("error" in parsed) errors[key] = parsed.error;
    else config[key] = parsed.value;
  }

  return { config: config as AgentConfig, errors };
}
