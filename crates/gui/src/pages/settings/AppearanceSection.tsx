import { useState } from "react";
import { NumberInput } from "../../components/atoms/NumberInput";
import { Select } from "../../components/atoms/Select";
import { CustomTypefaceSettings } from "../../components/settings/CustomTypefaceSettings";
import { ACCENTS, TYPE_PAIRINGS, usePreferencesStore } from "../../stores/preferencesStore";
import {
  isTextSizePercent,
  MAX_TEXT_SIZE_PERCENT,
  MIN_TEXT_SIZE_PERCENT,
  resolveTextSize,
  TEXT_SIZE_PRESETS,
  textSizePercent,
  TYPEFACE_ROLES,
} from "../../utils/readingAppearance";
import { SettingRow } from "./SettingsPrimitives";

function CustomTextScale({ percent, onChange }: { percent: number; onChange: (percent: number) => void }) {
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <label className="mt-2 grid gap-1 text-secondary text-fg-soft">
      Scale (%)
      <NumberInput
        aria-label="Scale (%)" value={draft ?? String(percent)} min={MIN_TEXT_SIZE_PERCENT} max={MAX_TEXT_SIZE_PERCENT}
        onValueChange={(text) => { setDraft(text); const next = Number(text); if (isTextSizePercent(next) && next !== percent) onChange(next); }}
        onBlur={() => { setDraft(null); }}
      />
    </label>
  );
}

export function AppearanceSection({ onSaved }: { onSaved: () => void }) {
  const theme = usePreferencesStore((s) => s.theme);
  const setTheme = usePreferencesStore((s) => s.setTheme);
  const textSize = usePreferencesStore((s) => s.textSize);
  const setTextSize = usePreferencesStore((s) => s.setTextSize);
  const typePairing = usePreferencesStore((s) => s.typePairing);
  const setTypePairing = usePreferencesStore((s) => s.setTypePairing);
  const useCustomTypeface = usePreferencesStore((s) => s.useCustomTypeface);
  const selectCustomTypeface = usePreferencesStore((s) => s.selectCustomTypeface);
  const customTypefaceBase = usePreferencesStore((s) => s.customTypefaceBase);
  const customTypefaces = usePreferencesStore((s) => s.customTypefaces);
  const accent = usePreferencesStore((s) => s.accent);
  const setAccent = usePreferencesStore((s) => s.setAccent);
  const baseLabel = TYPE_PAIRINGS.find(({ value }) => value === (customTypefaceBase ?? typePairing))?.label ?? "";

  return (
    <div className="mt-8 border-t border-[var(--color-line)]">
      <SettingRow anchor label="Theme" description="Choose whether Vertebrae follows the system, light, or dark appearance.">
        <Select
          aria-label="Theme" data-testid="settings-theme" value={theme}
          onChange={(e) => { setTheme(e.target.value as "light" | "dark" | "system"); onSaved(); }}
          options={[{ value: "system", label: "System" }, { value: "light", label: "Light" }, { value: "dark", label: "Dark" }]}
        />
      </SettingRow>
      <div className="border-b border-[var(--color-line)] py-5">
        <p className="text-content font-medium text-[var(--color-fg)]" data-settings-anchor>Accent</p>
        <p className="mb-3 mt-1 text-content text-[var(--color-fg-mute)]">Marks selection, focus and primary actions.</p>
        <div className="accent-swatches" role="radiogroup" aria-label="Accent" data-testid="settings-accent">
          {ACCENTS.map((o) => (
            <button
              key={o.value} type="button" role="radio" aria-checked={accent === o.value} aria-label={o.label}
              title={o.description} className="accent-swatch" data-accent={o.value}
              onClick={() => { setAccent(o.value); onSaved(); }}
            >
              <span aria-hidden="true" className="accent-swatch-chip" />
              <span className="accent-swatch-label">{o.label}</span>
            </button>
          ))}
        </div>
      </div>
      <SettingRow anchor label="Text size" description="Scales all text in the app.">
        <Select
          aria-label="Text size" value={typeof textSize === "number" ? "custom" : textSize}
          onChange={(e) => { setTextSize(e.target.value === "custom" ? textSizePercent(textSize) : resolveTextSize(e.target.value)); onSaved(); }}
          options={[
            ...TEXT_SIZE_PRESETS.map(({ value, label, percent }) => ({ value, label: `${label} · ${String(percent)}%` })),
            { value: "custom", label: typeof textSize === "number" ? `Custom · ${String(textSize)}%` : "Custom" },
          ]}
        />
        {typeof textSize === "number" && <CustomTextScale percent={textSize} onChange={(p) => { setTextSize(p); onSaved(); }} />}
      </SettingRow>
      <div className="mb-2 grid gap-2 rounded-[var(--radius-lg)] bg-bg-2 px-4 py-3" aria-label="Typography preview" role="group">
        <p className="text-content text-fg">What changed in this run?</p>
        <p className="t-prose text-fg-soft">The run paused at review. Two findings need a decision.</p>
        <code className="font-mono text-secondary text-fg-mute">review.ts</code>
      </div>
      <div className="border-b border-[var(--color-line)] py-5">
        <p className="text-content font-medium text-[var(--color-fg)]" data-settings-anchor>Typeface</p>
        <p className="mb-3 mt-1 text-content text-[var(--color-fg-mute)]">Each pairing sets the UI, reading text (chat replies, descriptions), titles and code.</p>
        <div className="type-cards" role="radiogroup" aria-label="Typeface" data-testid="settings-typeface">
          {TYPE_PAIRINGS.map((p) => (
            <button
              key={p.value} type="button" role="radio" aria-checked={!useCustomTypeface && typePairing === p.value}
              aria-label={p.label} title={p.description} className="type-card" data-type={p.value}
              onClick={() => { setTypePairing(p.value); onSaved(); }}
            >
              <span className="type-card-display">{p.label}</span>
            </button>
          ))}
          <button
            type="button" role="radio" aria-label="Custom typefaces" aria-checked={useCustomTypeface} className="type-card"
            onClick={() => { selectCustomTypeface(); onSaved(); }}
          >
            <span className="type-card-display">Custom</span>
            <span className="text-secondary text-fg-soft">Based on {baseLabel}</span>
            {TYPEFACE_ROLES.map(({ id, label }) => {
              const name = customTypefaces[id];
              return name ? <span key={id} className="truncate text-secondary text-fg-mute" title={name}>{label} · {name}</span> : null;
            })}
          </button>
        </div>
        {useCustomTypeface && <CustomTypefaceSettings onSaved={onSaved} />}
      </div>
    </div>
  );
}
