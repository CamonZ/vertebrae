import { useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import type { LocalChatHarnessCatalog } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { NumberInput } from "../../components/atoms/NumberInput";
import { Select } from "../../components/atoms/Select";
import { THINKING_LINE_VARIANTS } from "../../components/ThinkingLine/shaders";
import { usePreferencesStore, type ThinkingIndicatorStyle } from "../../stores/preferencesStore";
import type { GateSteeringThresholds } from "../../utils/gateDraft";
import { providerHarnessInfo, resolveDefaultProvider, useLocalChatDefaultsStore } from "../../utils/localChatDefaults";
import { openParakeetPage } from "../../parakeetRoute";
import { HarnessDefaultsSection } from "./HarnessDefaultsSection";
import { SettingRow } from "./SettingsPrimitives";

const GATE_STEERING_TIERS: { key: keyof GateSteeringThresholds; label: string; description: string }[] = [
  { key: "soft", label: "Hint after", description: "User turns without progress on a gate's answers before the agent is quietly reminded what is still needed." },
  { key: "form", label: "Show the form after", description: "User turns without progress before the remaining fields appear as a form in the chat." },
  { key: "escape", label: "Offer to stop after", description: "User turns without progress before the chat offers to keep going or stop the run." },
];

function TurnCountInput({ label, testId, value, onCommit }: {
  label: string; testId: string; value: number; onCommit: (turns: number) => void;
}) {
  const [text, setText] = useState(String(value));
  return (
    <NumberInput
      min={1} step={1} aria-label={label} data-testid={testId} value={text} invalid={!/^[1-9]\d*$/.test(text)}
      onValueChange={(next) => { setText(next); if (/^[1-9]\d*$/.test(next)) onCommit(Number(next)); }}
      onBlur={() => { setText(String(value)); }}
    />
  );
}

function GateSteeringSettings({ onSaved }: { onSaved: () => void }) {
  const thresholds = usePreferencesStore((s) => s.gateSteeringThresholds);
  const setThresholds = usePreferencesStore((s) => s.setGateSteeringThresholds);
  return (
    <div className="mt-8 border-t border-[var(--color-line)]">
      <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>Gate chats</p>
      {GATE_STEERING_TIERS.map((tier) => (
        <SettingRow key={tier.key} label={tier.label} description={tier.description}>
          <TurnCountInput
            label={tier.label} testId={`settings-gate-steering-${tier.key}`} value={thresholds[tier.key]}
            onCommit={(turns) => { setThresholds({ ...thresholds, [tier.key]: turns }); onSaved(); }}
          />
        </SettingRow>
      ))}
    </div>
  );
}

function DictationSettings() {
  const navigate = useNavigate();
  return (
    <div className="mt-8 border-t border-[var(--color-line)]">
      <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>Dictation</p>
      <SettingRow label="Speech model" description="Parakeet turns speech into text on this computer. Review it and its license before you download it.">
        <Button onClick={() => { openParakeetPage(navigate); }}>Set up dictation</Button>
      </SettingRow>
    </div>
  );
}

function HarnessCatalogContent({ catalog, isLoading, error, onSaved }: {
  catalog: LocalChatHarnessCatalog | null; isLoading: boolean; error: string | null; onSaved: () => void;
}) {
  const defaultProvider = useLocalChatDefaultsStore((s) => s.defaultProvider);
  const setDefaultProvider = useLocalChatDefaultsStore((s) => s.setDefaultProvider);
  const providerSections = useMemo(
    () => (catalog ? catalog.providers.flatMap((provider) => { const info = providerHarnessInfo(catalog, provider); return info ? [{ provider, info }] : []; }) : []),
    [catalog]
  );
  const availableProviders = useMemo(() => catalog?.providers.filter((p) => p.available) ?? [], [catalog]);
  const effectiveDefault = catalog ? resolveDefaultProvider(catalog, defaultProvider?.id) : null;

  if (isLoading) return <div className="mt-8 text-content text-[var(--color-fg-mute)]" role="status">Loading harness capabilities…</div>;
  if (error) return <div className="mt-8 rounded-[var(--radius-md)] border border-[var(--color-err)]/30 bg-[var(--color-err-wash)] p-4 text-content text-[var(--color-err)]" role="alert" data-testid="settings-error">{error}</div>;
  if (providerSections.length === 0) return <div className="mt-8 rounded-[var(--radius-md)] border border-dashed border-[var(--color-line-strong)] p-6 text-content text-[var(--color-fg-mute)]">No local chat harnesses are available.</div>;

  return (
    <div className="mt-8">
      <div className="border-t border-[var(--color-line)]">
        <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>New sessions</p>
        <SettingRow label="Default provider" description="The provider used for every new chat session. Custom providers come from [providers.<id>] in config.toml.">
          <Select
            aria-label="Default provider" data-testid="default-harness" value={effectiveDefault?.id ?? ""}
            onChange={(e) => {
              const p = availableProviders.find((c) => c.id === e.target.value);
              setDefaultProvider(p ? { id: p.id, harness: p.harness } : null);
              onSaved();
            }}
            disabled={availableProviders.length === 0}
            options={availableProviders.map((p) => ({
              value: p.id, label: `${p.label}${p.id === catalog?.default_provider ? " (provider default)" : ""}`,
            }))}
          />
        </SettingRow>
      </div>
      <div className="mt-5">
        <p className="mb-2 t-label text-[var(--color-fg-mute)]" data-settings-anchor>Harness defaults</p>
        <div className="space-y-7">
          {providerSections.map(({ provider, info }) => (
            <HarnessDefaultsSection provider={provider} info={info} key={provider.id} onSaved={onSaved} />
          ))}
        </div>
      </div>
    </div>
  );
}

export function ChatSection({ catalog, isLoading, error, onSaved }: {
  catalog: LocalChatHarnessCatalog | null; isLoading: boolean; error: string | null; onSaved: () => void;
}) {
  const storageWarning = useLocalChatDefaultsStore((s) => s.storageWarning);
  const thinkingIndicatorStyle = usePreferencesStore((s) => s.thinkingIndicatorStyle);
  const setThinkingIndicatorStyle = usePreferencesStore((s) => s.setThinkingIndicatorStyle);
  return (
    <>
      {storageWarning && (
        <p className="mt-4 rounded-[var(--radius-md)] border border-[var(--color-warn)]/30 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]" role="status" data-testid="settings-storage-warning">
          {storageWarning}
        </p>
      )}
      <div className="mt-8 border-t border-[var(--color-line)]">
        <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>Waiting state</p>
        <SettingRow label="Thinking indicator" description="Shimmer is a calm sweep of light; Uplink and Assembler animate a sci-fi status phrase.">
          <Select
            aria-label="Thinking indicator" data-testid="settings-thinking-indicator" value={thinkingIndicatorStyle}
            onChange={(e) => { setThinkingIndicatorStyle(e.target.value as ThinkingIndicatorStyle); onSaved(); }}
            options={THINKING_LINE_VARIANTS.map((v) => ({ value: v.id, label: v.name }))}
          />
        </SettingRow>
      </div>
      <DictationSettings />
      <GateSteeringSettings onSaved={onSaved} />
      <HarnessCatalogContent catalog={catalog} isLoading={isLoading} error={error} onSaved={onSaved} />
    </>
  );
}
