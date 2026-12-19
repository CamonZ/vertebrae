import { useMemo } from "react";
import type { LocalChatHarnessInfo, LocalChatProviderInfo, PermissionMode } from "../../bindings";
import { Select } from "../../components/atoms/Select";
import {
  hasStaleModelDefault,
  hasStalePermissionDefault,
  hasStalePersonalityDefault,
  hasStaleReasoningEffort,
  hasStaleSpeedTier,
  personalityOptionsForModel,
  resolveModelDefaultId,
  resolvePermissionDefault,
  resolvePersonalityDefault,
  resolveReasoningEffortDefault,
  resolveSpeedTierDefault,
  speedTiersForModel,
  useLocalChatDefaultsStore,
} from "../../utils/localChatDefaults";
import { SettingRow } from "./SettingsPrimitives";

interface DefaultChoice { id: string; label: string; isDefault: boolean; }
interface DefaultSelectRowProps {
  label: string; description: string; ariaLabel: string; testId: string;
  savedValue: string | null | undefined; effectiveLabel: string | null;
  stale: boolean; staleMessage: string; disabled: boolean;
  choices: readonly DefaultChoice[]; onChange: (value: string | null) => void;
  unavailableHint?: string;
}
type SavedDefaults = ReturnType<typeof useLocalChatDefaultsStore.getState>["defaults"][string];
interface RowCtx {
  providerId: string; prefix: string; info: LocalChatHarnessInfo;
  saved: SavedDefaults; effectiveModelId: string | null; onSaved: () => void;
}

const findLabel = (items: ReadonlyArray<{ id: string; label: string }>, id: string | null) =>
  id ? (items.find((i) => i.id === id)?.label ?? id) : null;

function DefaultSelectRow(p: DefaultSelectRowProps) {
  const defaultLabel = p.effectiveLabel ? `Provider default (${p.effectiveLabel})` : "Provider default";
  const staleOption = p.stale && p.savedValue ? [{ value: p.savedValue, label: `Unavailable: ${p.savedValue}` }] : [];
  return (
    <SettingRow label={p.label} description={p.description}>
      <Select
        aria-label={p.ariaLabel} data-testid={p.testId} value={p.savedValue ?? ""} disabled={p.disabled}
        onChange={(e) => { p.onChange(e.target.value || null); }}
        options={[
          { value: "", label: defaultLabel },
          ...staleOption,
          ...p.choices.map((c) => ({ value: c.id, label: `${c.label}${c.isDefault ? " (harness default)" : ""}` })),
        ]}
      />
      {p.stale && <p className="mt-1 text-secondary text-[var(--color-warn)]">{p.staleMessage}</p>}
      {p.unavailableHint && <p className="mt-1 text-secondary text-[var(--color-fg-mute)]">{p.unavailableHint}</p>}
    </SettingRow>
  );
}

const PERSONALITY_COPY = {
  claude: { label: "Output style", noun: "style", aria: "output style", desc: "Changes how new Claude sessions communicate; resumed sessions keep their existing style." },
  other: { label: "Personality", noun: "personality", aria: "personality", desc: "Changes how a supported Codex model communicates in new sessions." },
};

function modelRow({ providerId, prefix, info, saved, effectiveModelId, onSaved }: RowCtx): DefaultSelectRowProps {
  const effectiveLabel = findLabel(info.models, effectiveModelId);
  return {
    label: "Default model", description: "Used when a new chat does not choose a model.",
    ariaLabel: `${info.label} default model`, testId: `${prefix}-default-model`,
    savedValue: saved?.modelId, effectiveLabel, stale: hasStaleModelDefault(info, saved?.modelId),
    staleMessage: `Saved model is unavailable; new chats use ${effectiveLabel ?? "Provider default"}.`,
    disabled: !info.available || info.models.length === 0,
    choices: info.models.map((m) => ({ id: m.id, label: m.label, isDefault: m.id === info.default_model_id })),
    onChange: (v) => { useLocalChatDefaultsStore.getState().setModelDefault(providerId, v); onSaved(); },
  };
}

function speedRow({ providerId, prefix, info, saved, effectiveModelId, onSaved }: RowCtx): DefaultSelectRowProps | null {
  const tiers = speedTiersForModel(info, effectiveModelId);
  const stale = hasStaleSpeedTier(info, saved?.speedTier, effectiveModelId);
  if (tiers.length <= 1 && !stale) return null;
  const effective = resolveSpeedTierDefault(info, saved?.speedTier, effectiveModelId);
  return {
    label: "Speed tier", description: "Controls whether a new chat uses the standard or fast provider path.",
    ariaLabel: `${info.label} speed tier`, testId: `${prefix}-default-speed-tier`,
    savedValue: saved?.speedTier, effectiveLabel: findLabel(tiers, effective), stale,
    staleMessage: "Saved speed tier is unavailable for the selected model; new chats use the provider default.",
    disabled: !info.available,
    choices: tiers.map((t) => ({ id: t.id, label: t.label, isDefault: Boolean(t.is_default) })),
    onChange: (v) => { useLocalChatDefaultsStore.getState().setSpeedTierDefault(providerId, v); onSaved(); },
  };
}

function personalityRow({ providerId, prefix, info, saved, effectiveModelId, onSaved }: RowCtx): DefaultSelectRowProps {
  const options = personalityOptionsForModel(info, effectiveModelId);
  const effective = resolvePersonalityDefault(info, saved?.personality, effectiveModelId);
  const c = info.harness === "claude" ? PERSONALITY_COPY.claude : PERSONALITY_COPY.other;
  const hint = !info.available && options.length === 0 ? "Unavailable until this harness is installed and its capabilities are discovered." : undefined;
  return {
    label: c.label, description: c.desc, ariaLabel: `${info.label} ${c.aria}`, testId: `${prefix}-default-personality`,
    savedValue: saved?.personality, effectiveLabel: findLabel(info.personality_options ?? [], effective),
    stale: hasStalePersonalityDefault(info, saved?.personality, effectiveModelId),
    staleMessage: `Saved ${c.noun} is unavailable; new chats use the provider default.`,
    disabled: !info.available || options.length === 0,
    choices: options.map((o) => ({ id: o.id, label: o.label, isDefault: Boolean(o.is_default) })),
    onChange: (v) => { useLocalChatDefaultsStore.getState().setPersonalityDefault(providerId, v); onSaved(); },
    ...(hint ? { unavailableHint: hint } : {}),
  };
}

function effortRow({ providerId, prefix, info, saved, effectiveModelId, onSaved }: RowCtx, efforts: LocalChatHarnessInfo["reasoning_efforts"]): DefaultSelectRowProps | null {
  if (info.reasoning_efforts.length === 0) return null;
  const effective = resolveReasoningEffortDefault(info, saved?.reasoningEffort, effectiveModelId);
  return {
    label: "Reasoning effort", description: "Controls how much reasoning a new chat can use.",
    ariaLabel: `${info.label} reasoning effort`, testId: `${prefix}-default-reasoning-effort`,
    savedValue: saved?.reasoningEffort, effectiveLabel: findLabel(efforts, effective),
    stale: hasStaleReasoningEffort(info, saved?.reasoningEffort, effectiveModelId),
    staleMessage: "Saved effort is unavailable for the selected model; new chats use the provider default.",
    disabled: !info.available || efforts.length === 0,
    choices: efforts.map((e) => ({ id: e.id, label: e.label, isDefault: e.id === info.default_reasoning_effort })),
    onChange: (v) => { useLocalChatDefaultsStore.getState().setReasoningEffortDefault(providerId, v); onSaved(); },
  };
}

function permissionRow({ providerId, prefix, info, saved, onSaved }: RowCtx): DefaultSelectRowProps {
  const modes = info.permission_modes ?? [];
  const effectiveLabel = findLabel(modes, resolvePermissionDefault(info, saved?.permissionMode));
  return {
    label: "Permission policy", description: "Controls how tool and file-change requests are handled.",
    ariaLabel: `${info.label} default permission`, testId: `${prefix}-default-permission`,
    savedValue: saved?.permissionMode, effectiveLabel, stale: hasStalePermissionDefault(info, saved?.permissionMode),
    staleMessage: `Saved policy is unavailable; new chats use ${effectiveLabel ?? "Provider default"}.`,
    disabled: !info.available || modes.length === 0,
    choices: modes.map((m) => ({ id: m.id, label: m.label, isDefault: Boolean(m.is_default) })),
    onChange: (v) => { useLocalChatDefaultsStore.getState().setPermissionDefault(providerId, v as PermissionMode | null); onSaved(); },
  };
}

export function HarnessDefaultsSection({ provider, info, onSaved }: {
  provider: LocalChatProviderInfo; info: LocalChatHarnessInfo; onSaved: () => void;
}) {
  const providerId = provider.id;
  const prefix = provider.custom ? `provider-${provider.id}` : info.harness;
  const saved = useLocalChatDefaultsStore((s) => s.defaults[providerId]);
  const resetProvider = useLocalChatDefaultsStore((s) => s.resetProvider);
  const effectiveModelId = resolveModelDefaultId(info, saved?.modelId);

  const efforts = useMemo(() => {
    const ids = info.models.find((m) => m.id === effectiveModelId)?.supported_reasoning_effort_ids;
    if (!ids) return info.reasoning_efforts;
    const supported = new Set(ids);
    return info.reasoning_efforts.filter((e) => supported.has(e.id));
  }, [effectiveModelId, info]);

  const ctx: RowCtx = { providerId, prefix, info, saved, effectiveModelId, onSaved };
  const rows = [modelRow(ctx), speedRow(ctx), personalityRow(ctx), effortRow(ctx, efforts), permissionRow(ctx)]
    .filter((r): r is DefaultSelectRowProps => r !== null);

  return (
    <section className="border-t border-[var(--color-line)]" data-testid={`harness-defaults-${prefix}`}>
      <div className="flex items-center justify-between gap-4 pt-7">
        <div className="flex items-center gap-2">
          <h2 className="font-serif text-xl text-[var(--color-fg)]" data-settings-anchor data-settings-anchor-depth="2">{info.label}</h2>
          <span className={`rounded-full px-2 py-0.5 text-meta ${info.available ? "bg-[var(--color-ok-wash)] text-[var(--color-ok)]" : "bg-[var(--color-warn-wash)] text-[var(--color-warn)]"}`}>
            {info.available ? "Available" : "Unavailable"}
          </span>
        </div>
        {saved && Object.values(saved).some(Boolean) && (
          <button
            type="button" onClick={() => { resetProvider(providerId); onSaved(); }}
            className="shrink-0 text-secondary font-medium text-[var(--color-accent)] hover:underline"
            data-testid={`reset-harness-defaults-${prefix}`}
          >
            Reset
          </button>
        )}
      </div>
      <p className="mt-1 max-w-2xl text-content leading-5 text-[var(--color-fg-soft)]">
        Defaults for new {info.label} chats. Running and resumed sessions keep their existing configuration.
      </p>
      {!info.available && info.unavailable_reason && (
        <p className="mt-4 rounded-[var(--radius-md)] border border-[var(--color-warn)]/30 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]" data-testid={`harness-unavailable-${prefix}`}>
          {info.unavailable_reason}
        </p>
      )}
      <div className="mt-4 divide-y divide-[var(--color-line)]">
        {rows.map((row) => <DefaultSelectRow key={row.testId} {...row} />)}
      </div>
    </section>
  );
}
