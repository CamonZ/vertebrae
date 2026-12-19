import { describe, expect, it } from "vitest";
import type { AgentConfig } from "../bindings";
import { formatAgentModelLabel } from "./agentConfigLabel";

const config = (overrides?: Partial<AgentConfig>): AgentConfig => ({
  model: null,
  codex_model_provider: null,
  fallback_model: null,
  reasoning_effort: null,
  speed_tier: null,
  personality: null,
  verbosity: null,
  system_prompt: null,
  append_system_prompt: null,
  agents: null,
  tools: [],
  allowed_tools: [],
  disallowed_tools: [],
  permission_mode: null,
  max_budget_usd: null,
  mcp_config: [],
  plugin_dirs: [],
  json_schema: null,
  ...overrides,
});

describe("formatAgentModelLabel", () => {
  it("formats default, model-only, and model:effort labels", () => {
    expect(formatAgentModelLabel(config())).toBe("default");
    expect(formatAgentModelLabel(config({ model: "gpt-5.5" }))).toBe("gpt-5.5");
    expect(formatAgentModelLabel(config({ model: "gpt-5.5", reasoning_effort: "medium" }))).toBe("gpt-5.5:medium");
    expect(formatAgentModelLabel(config({ reasoning_effort: "medium" }))).toBe("default");
  });
});
