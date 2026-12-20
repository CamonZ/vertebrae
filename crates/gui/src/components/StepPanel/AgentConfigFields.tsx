import type { StepHarness } from "../../bindings";
import { STEP_HARNESS_LABELS, STEP_REASONING_EFFORTS } from "../WorkflowAtlas/inspector/stepHarnessOptions";
import { AGENT_CONFIG_LABELS, droppedAgentKeys, supportsAgentKey, type AgentConfigDraft, type AgentConfigKey } from "./agentConfig";
import { ChoiceField, CodeField, TextField, TokenListField } from "./fields";
import type { FieldErrors } from "./stepDraft";
import { modelOptions, type StepProvider } from "./stepProviders";

const DEFAULT_OPTION = { value: "", label: "Provider default" };

const options = (values: readonly string[]) => [DEFAULT_OPTION, ...values.map((value) => ({ value, label: value }))];

const ADVANCED_KEYS: readonly AgentConfigKey[] = ["append_system_prompt", "allowed_tools", "disallowed_tools", "mcp_config", "plugin_dirs", "agents", "json_schema"];

const PERMISSION_MODES = ["default", "acceptEdits", "plan", "auto", "dontAsk", "bypassPermissions"];

interface AgentConfigFieldsProps {
  harness: StepHarness;
  provider: StepProvider;
  value: AgentConfigDraft;
  errors: FieldErrors;
  onChange: (value: AgentConfigDraft) => void;
}

export function AgentConfigFields({ harness, provider, value, errors, onChange }: AgentConfigFieldsProps) {
  const dropped = droppedAgentKeys(value, harness);

  const shows = (key: AgentConfigKey) => supportsAgentKey(harness, key);
  const error = (key: AgentConfigKey) => errors[`agent_config.${key}`];
  const advanced = ADVANCED_KEYS.filter(shows);
  const advancedInUse = advanced.some((key) => value[key].length > 0 || error(key) !== undefined);
  const set = (key: AgentConfigKey) => (next: string | string[]) => { onChange({ ...value, [key]: next }); };

  const text = (key: AgentConfigKey, extra: { help?: string; multiline?: boolean; mono?: boolean; placeholder?: string; inputMode?: "decimal" } = {}) =>
    shows(key) && <TextField label={AGENT_CONFIG_LABELS[key]} value={value[key] as string} onChange={set(key)} error={error(key)} {...extra} />;

  const choice = (key: AgentConfigKey, values: readonly string[]) =>
    shows(key) && <ChoiceField label={AGENT_CONFIG_LABELS[key]} value={value[key] as string} options={options(values)} onChange={set(key)} error={error(key)} />;

  const model = (key: AgentConfigKey, emptyLabel: string) =>
    shows(key) && <ChoiceField label={AGENT_CONFIG_LABELS[key]} value={value[key] as string} options={modelOptions(provider, value[key] as string, emptyLabel)} onChange={set(key)} error={error(key)} testId={`step-${key.replace("_", "-")}-select`} />;

  const tokens = (key: AgentConfigKey, placeholder: string) =>
    shows(key) && <TokenListField label={AGENT_CONFIG_LABELS[key]} value={value[key] as string[]} onChange={set(key)} placeholder={placeholder} error={error(key)} />;

  const json = (key: AgentConfigKey, help: string) =>
    shows(key) && <CodeField label={AGENT_CONFIG_LABELS[key]} language="json" value={value[key] as string} onChange={set(key)} help={help} error={error(key)} />;

  return (
    <>
      <fieldset className="grid grid-cols-2 gap-3">
        <legend className="sr-only">Model</legend>
        {model("model", "Provider default")}
        {model("fallback_model", "None")}
        {text("codex_model_provider", { placeholder: "None" })}
        {choice("reasoning_effort", STEP_REASONING_EFFORTS[harness])}
        {choice("speed_tier", ["default", "fast"])}
        {harness === "codex" ? choice("personality", ["none", "friendly", "pragmatic"]) : text("personality", { placeholder: "Provider default" })}
        {choice("verbosity", ["low", "medium", "high"])}
      </fieldset>

      {text("system_prompt", { multiline: true, help: "Replaces the harness system prompt" })}

      {shows("permission_mode") && (
        <fieldset className="grid grid-cols-2 gap-3">
          <legend className="sr-only">Permissions</legend>
          {choice("permission_mode", PERMISSION_MODES)}
          {text("max_budget_usd", { inputMode: "decimal", placeholder: "No limit", mono: true })}
        </fieldset>
      )}

      {tokens("tools", "Add a tool, then press Enter")}

      {advanced.length > 0 && (
        <details open={advancedInUse || undefined}>
          <summary className="cursor-pointer text-secondary font-medium text-[var(--color-fg-mute)] hover:text-[var(--color-fg)]">Advanced options</summary>
          <div className="mt-3 flex flex-col gap-3">
            {text("append_system_prompt", { multiline: true, help: "Added after the harness system prompt" })}
            {tokens("allowed_tools", "Add a tool pattern, then press Enter")}
            {tokens("disallowed_tools", "Add a tool pattern, then press Enter")}
            {tokens("mcp_config", "Add an MCP config path or JSON, then press Enter")}
            {tokens("plugin_dirs", "Add a directory, then press Enter")}
            {json("agents", "Subagent definitions keyed by name")}
            {json("json_schema", "Schema the harness enforces on its reply")}
          </div>
        </details>
      )}

      {dropped.length > 0 && (
        <p className="text-meta text-[var(--color-warn-fg)]" role="status">
          Not saved with {STEP_HARNESS_LABELS[harness]}: {dropped.map((key) => AGENT_CONFIG_LABELS[key]).join(", ")}
        </p>
      )}
    </>
  );
}
