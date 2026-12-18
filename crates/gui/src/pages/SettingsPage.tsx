import { useUIStore } from "../stores/uiStore";
import { usePreferencesStore, ACCENTS, TYPE_PAIRINGS, type ThinkingIndicatorStyle } from "../stores/preferencesStore";
import { InlineDiscussionSettings } from "../components/settings/InlineDiscussionSettings";
import {
  SharedConfigSettings,
  type ConfigSection,
} from "../components/settings/SharedConfigSettings";
import { lazy, Suspense, useEffect, useMemo, useRef, useState } from "react";
import type { ReactNode } from "react";
import {
  commands,
  events,
  type LocalChatHarnessCatalog,
  type LocalChatHarnessInfo,
  type LocalChatProviderInfo,
  type LocalFileEditor,
  type PermissionMode,
} from "../bindings";
import { Icon } from "../components/atoms/Icon";
import { Badge } from "../components/atoms/Badge";
import { Button } from "../components/atoms/Button";
import { Modal } from "../components/molecules/Modal";
import { Select } from "../components/atoms/Select";
import { MarkdownContent } from "../components/shared/MarkdownContent";
import {
  GUI_UPDATE_CHANNELS,
  GUI_UPDATE_CHANNEL,
  selectGuiUpdateChannel,
  useGuiUpdateStore,
  type GuiUpdateChannel,
  type GuiUpdateComponentInfo,
  type GuiUpdateComponentKey,
  type GuiUpdateInfo,
  type GuiUpdateApplyState,
  type GuiUpdateState,
  type LocalBackendAdoptionState,
  type LocalBackendUpdateApplyState,
  type LocalBackendUpdateInfo,
} from "../stores/guiUpdateStore";
import {
  adoptLocalBackend,
  applyApprovedGuiUpdate,
  applyApprovedLocalBackendUpdate,
  refreshLocalBackendUpdateState,
  relaunchGuiApplication,
} from "../update";
import { NumberInput } from "../components/atoms/NumberInput";
import { THINKING_LINE_VARIANTS } from "../components/ThinkingLine/shaders";
import {
  isTextSizePercent,
  MAX_TEXT_SIZE_PERCENT,
  MIN_TEXT_SIZE_PERCENT,
  TEXT_SIZE_PRESETS,
  textSizePercent,
  resolveTextSize,
  TYPEFACE_ROLES,
} from "../utils/readingAppearance";
import { CustomTypefaceSettings } from "../components/settings/CustomTypefaceSettings";
import { useIsLightTheme } from "../hooks/useTheme";
import type { GateSteeringThresholds } from "../utils/gateDraft";
import {
  DIFF_CHOICES,
  codeThemesFor,
  INLINE_CODE_BACKGROUNDS,
  INLINE_CODE_FOREGROUNDS,
  inlineCodeColorValue,
  resolveCodeTheme,
  resolveDiffPreferences,
  type ColorScheme,
  type DiffPreferences,
} from "../utils/codeAppearance";
import {
  hasStaleModelDefault,
  hasStalePermissionDefault,
  hasStalePersonalityDefault,
  hasStaleReasoningEffort,
  hasStaleSpeedTier,
  personalityOptionsForModel,
  providerHarnessInfo,
  resolveDefaultProvider,
  resolveModelDefaultId,
  resolvePersonalityDefault,
  resolvePermissionDefault,
  resolveReasoningEffortDefault,
  resolveSpeedTierDefault,
  speedTiersForModel,
  useLocalChatDefaultsStore,
} from "../utils/localChatDefaults";
import { useShellHeader } from "../hooks/useShellHeader";
import { SettingsNavTree } from "../components/settings/SettingsNavTree";
import { VertebraeModelSettings } from "../components/settings/vertebraeModel/VertebraeModelSettings";

function modelLabel(
  info: LocalChatHarnessInfo,
  modelId: string | null
): string {
  if (!modelId) return "Provider default";
  return info.models.find((model) => model.id === modelId)?.label ?? modelId;
}

function permissionLabel(
  info: LocalChatHarnessInfo,
  permissionMode: PermissionMode | null
): string {
  if (!permissionMode) return "Provider default";
  return (
    info.permission_modes?.find((mode) => mode.id === permissionMode)?.label ??
    permissionMode
  );
}

function personalityLabel(
  info: LocalChatHarnessInfo,
  personality: string | null
): string {
  if (!personality) return "Provider default";
  return (
    info.personality_options?.find((option) => option.id === personality)
      ?.label ?? personality
  );
}

function SettingRow({
  label,
  description,
  children,
  anchor = false,
}: {
  label: string;
  description: string;
  children: ReactNode;
  /** List this row as a section in the settings tree. */
  anchor?: boolean;
}) {
  return (
    <div className="grid gap-3 py-4 sm:grid-cols-[minmax(0,1fr)_minmax(220px,320px)] sm:items-center sm:gap-8">
      <div>
        <p
          className="text-content font-medium text-[var(--color-fg)]"
          data-settings-anchor={anchor ? "" : undefined}
        >
          {label}
        </p>
        <p className="mt-1 text-content leading-5 text-[var(--color-fg-soft)]">
          {description}
        </p>
      </div>
      <div>{children}</div>
    </div>
  );
}

function CustomTextScale({
  percent,
  onChange,
}: {
  percent: number;
  onChange(percent: number): void;
}) {
  const [draft, setDraft] = useState<string | null>(null);

  return (
    <label className="mt-2 grid gap-1 text-secondary text-fg-soft">
      Scale (%)
      <NumberInput
        aria-label="Scale (%)"
        value={draft ?? String(percent)}
        min={MIN_TEXT_SIZE_PERCENT}
        max={MAX_TEXT_SIZE_PERCENT}
        onValueChange={(text) => {
          setDraft(text);
          const next = Number(text);
          if (isTextSizePercent(next) && next !== percent) onChange(next);
        }}
        onBlur={() => setDraft(null)}
      />
    </label>
  );
}

const GATE_STEERING_TIERS: {
  key: keyof GateSteeringThresholds;
  label: string;
  description: string;
}[] = [
  {
    key: "soft",
    label: "Hint after",
    description:
      "User turns without progress on a gate's answers before the agent is quietly reminded what is still needed.",
  },
  {
    key: "form",
    label: "Show the form after",
    description:
      "User turns without progress before the remaining fields appear as a form in the chat.",
  },
  {
    key: "escape",
    label: "Offer to stop after",
    description:
      "User turns without progress before the chat offers to keep going or stop the run.",
  },
];

/** A positive whole number of turns; only valid entries are saved. */
function TurnCountInput({
  label,
  testId,
  value,
  onCommit,
}: {
  label: string;
  testId: string;
  value: number;
  onCommit: (turns: number) => void;
}) {
  const [text, setText] = useState(String(value));
  return (
    <NumberInput
      min={1}
      step={1}
      aria-label={label}
      data-testid={testId}
      value={text}
      invalid={!/^[1-9]\d*$/.test(text)}
      onValueChange={(next) => {
        setText(next);
        if (/^[1-9]\d*$/.test(next)) {
          onCommit(Number(next));
        }
      }}
      onBlur={() => setText(String(value))}
    />
  );
}

function GateSteeringSettings({ onSaved }: { onSaved: () => void }) {
  const thresholds = usePreferencesStore((state) => state.gateSteeringThresholds);
  const setThresholds = usePreferencesStore((state) => state.setGateSteeringThresholds);
  return (
    <div className="mt-8 border-t border-[var(--color-line)]">
      <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>
        Gate chats
      </p>
      {GATE_STEERING_TIERS.map((tier) => (
        <SettingRow
          key={tier.key}
          label={tier.label}
          description={tier.description}
        >
          <TurnCountInput
            label={tier.label}
            testId={`settings-gate-steering-${tier.key}`}
            value={thresholds[tier.key]}
            onCommit={(turns) => {
              setThresholds({ ...thresholds, [tier.key]: turns });
              onSaved();
            }}
          />
        </SettingRow>
      ))}
    </div>
  );
}

const PatchFiles = lazy(
  () => import("../components/thread/toolChange/PatchFiles")
);

const CODE_PREVIEW_MARKDOWN = [
  "Run `npm run build` before opening `src/main.ts`.",
  "",
  "```ts",
  "export function greet(name: string): string {",
  "  // Template literals keep this short",
  "  return `Hello, ${name}!`;",
  "}",
  "```",
].join("\n");

const DIFF_PREVIEW_PATCH = [
  "diff --git a/src/greet.ts b/src/greet.ts",
  "--- a/src/greet.ts",
  "+++ b/src/greet.ts",
  "@@ -1,4 +1,4 @@",
  " export function greet(name: string): string {",
  '-  return "Hello, " + name;',
  "+  return `Hello, ${name}!`;",
  " }",
  " ",
  "@@ -12,3 +12,4 @@",
  " export function farewell(name: string): string {",
  '-  return "Goodbye " + name;',
  "+  const trimmed = name.trim();",
  "+  return `Goodbye, ${trimmed}.`;",
  " }",
  "",
].join("\n");

const CODE_THEME_DESCRIPTIONS: Record<ColorScheme, string> = {
  dark: "Syntax colors for chat code blocks and diffs. Vertebrae is dark, so dark themes are listed; light appearance keeps its own choice.",
  light:
    "Syntax colors for chat code blocks and diffs. Vertebrae is light, so light themes are listed; dark appearance keeps its own choice.",
};

type DiffChoiceKey = keyof typeof DIFF_CHOICES;

const DIFF_CHOICE_ROWS: {
  key: DiffChoiceKey;
  label: string;
  description: string;
}[] = [
  {
    key: "diffStyle",
    label: "Diff layout",
    description: "Show changes in one column or old and new side by side.",
  },
  {
    key: "diffIndicators",
    label: "Change markers",
    description: "How added and removed lines are marked in the gutter.",
  },
  {
    key: "lineDiffType",
    label: "Inline changes",
    description:
      "Highlight the exact words or characters that changed within a line.",
  },
  {
    key: "overflow",
    label: "Long lines",
    description: "Scroll long lines horizontally or wrap them.",
  },
  {
    key: "hunkSeparators",
    label: "Hunk separators",
    description: "What appears between separate groups of changes.",
  },
];

const DIFF_TOGGLE_ROWS: {
  key: "lineNumbers" | "backgrounds";
  label: string;
  description: string;
}[] = [
  {
    key: "lineNumbers",
    label: "Diff line numbers",
    description: "Show old and new line numbers beside each line.",
  },
  {
    key: "backgrounds",
    label: "Change backgrounds",
    description: "Tint added and removed lines in addition to their markers.",
  },
];

function inlineColorOptions(
  options: readonly { id: string; label: string; value: string }[],
  defaultLabel = "Hearth default",
  showSwatches = false
) {
  return [
    {
      value: "",
      label: defaultLabel,
      swatch: showSwatches ? "var(--color-accent)" : undefined,
    },
    ...options.map((option) => ({
      value: option.id,
      label: option.label,
      swatch: showSwatches ? option.value : undefined,
    })),
  ];
}

function CodeAppearanceSettings({ onSaved }: { onSaved: () => void }) {
  const codeThemes = {
    dark: usePreferencesStore((state) => state.codeThemeDark),
    light: usePreferencesStore((state) => state.codeThemeLight),
  };
  // The picker lists and edits the themes for the effective appearance
  // (forced, or the OS when set to System); the other choice is kept.
  const scheme: ColorScheme = useIsLightTheme() ? "light" : "dark";
  const setCodeTheme = usePreferencesStore((state) => state.setCodeTheme);
  const foreground = usePreferencesStore((state) => state.inlineCodeForeground);
  const setForeground = usePreferencesStore((state) => state.setInlineCodeForeground);
  const background = usePreferencesStore((state) => state.inlineCodeBackground);
  const setBackground = usePreferencesStore((state) => state.setInlineCodeBackground);
  const resetInlineCodeStyle = usePreferencesStore(
    (state) => state.resetInlineCodeStyle
  );
  // Unknown stored values fall back to the defaults the renderers use.
  const foregroundValue = inlineCodeColorValue(
    INLINE_CODE_FOREGROUNDS,
    foreground
  )
    ? (foreground ?? "")
    : "";
  const backgroundValue = inlineCodeColorValue(
    INLINE_CODE_BACKGROUNDS,
    background
  )
    ? (background ?? "")
    : "";

  return (
    <div className="mt-8 border-t border-[var(--color-line)]">
      <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>
        Code
      </p>
      <SettingRow
        label="Code theme"
        description={CODE_THEME_DESCRIPTIONS[scheme]}
      >
        <Select
          key={scheme}
          aria-label="Code theme"
          data-testid="settings-code-theme"
          data-scheme={scheme}
          value={resolveCodeTheme(codeThemes[scheme], scheme)}
          onChange={(event) => {
            setCodeTheme(scheme, event.target.value);
            onSaved();
          }}
          options={codeThemesFor(scheme).map((theme) => ({
            value: theme.name,
            label: theme.label,
          }))}
        />
      </SettingRow>
      <SettingRow
        label="Inline code text"
        description="Text color for inline code, file references and links in chat."
      >
        <Select
          aria-label="Inline code text"
          data-testid="settings-inline-code-foreground"
          value={foregroundValue}
          onChange={(event) => {
            setForeground(event.target.value || null);
            onSaved();
          }}
          options={inlineColorOptions(
            INLINE_CODE_FOREGROUNDS,
            "App accent (default)",
            true
          )}
        />
      </SettingRow>
      <SettingRow
        label="Inline code background"
        description="Background for inline code and file references in chat."
      >
        <div className="flex items-center gap-2">
          <Select
            aria-label="Inline code background"
            data-testid="settings-inline-code-background"
            value={backgroundValue}
            onChange={(event) => {
              setBackground(event.target.value || null);
              onSaved();
            }}
            options={inlineColorOptions(INLINE_CODE_BACKGROUNDS)}
          />
          <Button
            size="sm"
            variant="ghost"
            data-testid="settings-inline-code-reset"
            disabled={!foregroundValue && !backgroundValue}
            onClick={() => {
              resetInlineCodeStyle();
              onSaved();
            }}
          >
            Reset
          </Button>
        </div>
      </SettingRow>
      <section
        aria-label="Code preview"
        className="mb-4 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 text-content text-[var(--color-fg)]"
        data-testid="settings-code-preview"
      >
        <MarkdownContent text={CODE_PREVIEW_MARKDOWN} />
      </section>
    </div>
  );
}

function DiffSettings({ onSaved }: { onSaved: () => void }) {
  const stored = usePreferencesStore((state) => state.diffPreferences);
  const setDiffPreferences = usePreferencesStore((state) => state.setDiffPreferences);
  const resetDiffPreferences = usePreferencesStore(
    (state) => state.resetDiffPreferences
  );
  const preferences = resolveDiffPreferences(stored);
  const update = (change: Partial<DiffPreferences>) => {
    setDiffPreferences(change);
    onSaved();
  };

  return (
    <div className="mt-8 border-t border-[var(--color-line)]">
      <div className="flex items-center justify-between pt-5">
        <p className="t-label text-[var(--color-fg-mute)]" data-settings-anchor>
          Diffs
        </p>
        <Button
          size="sm"
          variant="ghost"
          data-testid="settings-diff-reset"
          disabled={
            JSON.stringify(preferences) ===
            JSON.stringify(resolveDiffPreferences(undefined))
          }
          onClick={() => {
            resetDiffPreferences();
            onSaved();
          }}
        >
          Reset diff options
        </Button>
      </div>
      {DIFF_CHOICE_ROWS.map((row) => (
        <SettingRow
          key={row.key}
          label={row.label}
          description={row.description}
        >
          <Select
            aria-label={row.label}
            data-testid={`settings-diff-${row.key}`}
            value={preferences[row.key]}
            onChange={(event) =>
              update({
                [row.key]: event.target.value,
              } as Partial<DiffPreferences>)
            }
            options={DIFF_CHOICES[row.key].map((choice) => ({
              value: choice.value,
              label: choice.label,
            }))}
          />
        </SettingRow>
      ))}
      {DIFF_TOGGLE_ROWS.map((row) => (
        <SettingRow
          key={row.key}
          label={row.label}
          description={row.description}
        >
          <Select
            aria-label={row.label}
            data-testid={`settings-diff-${row.key}`}
            value={preferences[row.key] ? "on" : "off"}
            onChange={(event) =>
              update({ [row.key]: event.target.value === "on" })
            }
            options={[
              { value: "on", label: "Shown" },
              { value: "off", label: "Hidden" },
            ]}
          />
        </SettingRow>
      ))}
      <section
        aria-label="Diff preview"
        className="mb-4 overflow-hidden rounded-md border border-border/50"
        data-testid="settings-diff-preview"
      >
        <Suspense
          fallback={
            <div className="px-3 py-3 font-mono text-meta text-fg-mute">
              Loading diff preview…
            </div>
          }
        >
          <PatchFiles patch={DIFF_PREVIEW_PATCH} />
        </Suspense>
      </section>
    </div>
  );
}

function SaveIndicator({ visible }: { visible: boolean }) {
  if (!visible) return null;
  return (
    <span
      className="inline-flex items-center gap-1.5 text-secondary text-[var(--color-ok)]"
      data-testid="settings-saved-indicator"
      role="status"
    >
      <Icon
        size="sm"
        label="Saved"
        className="animate-fade-in-up"
        data-testid="settings-saved-icon"
      >
        <path d="m5 12 4 4L19 6" />
      </Icon>
      Saved
    </span>
  );
}

function HarnessDefaultsSection({
  provider,
  info,
  onSaved,
}: {
  provider: LocalChatProviderInfo;
  info: LocalChatHarnessInfo;
  onSaved: () => void;
}) {
  // Defaults are saved per provider. Built-in providers keep their harness
  // test IDs; custom providers are addressed by provider ID.
  const providerId = provider.id;
  const testIdPrefix = provider.custom
    ? `provider-${provider.id}`
    : info.harness;
  const saved = useLocalChatDefaultsStore(
    (state) => state.defaults[providerId]
  );
  const setModelDefault = useLocalChatDefaultsStore(
    (state) => state.setModelDefault
  );
  const setReasoningEffortDefault = useLocalChatDefaultsStore(
    (state) => state.setReasoningEffortDefault
  );
  const setSpeedTierDefault = useLocalChatDefaultsStore(
    (state) => state.setSpeedTierDefault
  );
  const setPermissionDefault = useLocalChatDefaultsStore(
    (state) => state.setPermissionDefault
  );
  const setPersonalityDefault = useLocalChatDefaultsStore(
    (state) => state.setPersonalityDefault
  );
  const resetProvider = useLocalChatDefaultsStore(
    (state) => state.resetProvider
  );
  const permissionModes = info.permission_modes ?? [];
  const effectiveModelId = resolveModelDefaultId(info, saved?.modelId);
  const effectivePermissionMode = resolvePermissionDefault(
    info,
    saved?.permissionMode
  );
  const reasoningEfforts = useMemo(() => {
    const selectedModel = info.models.find(
      (model) => model.id === effectiveModelId
    );
    const supportedIds = selectedModel?.supported_reasoning_effort_ids;
    if (!supportedIds) return info.reasoning_efforts;
    const supported = new Set(supportedIds);
    return info.reasoning_efforts.filter((effort) => supported.has(effort.id));
  }, [effectiveModelId, info]);
  const personalityOptions = personalityOptionsForModel(info, effectiveModelId);
  const effectivePersonality = resolvePersonalityDefault(
    info,
    saved?.personality,
    effectiveModelId
  );
  const effectiveReasoningEffort = resolveReasoningEffortDefault(
    info,
    saved?.reasoningEffort,
    effectiveModelId
  );
  const speedTiers = speedTiersForModel(info, effectiveModelId);
  const effectiveSpeedTier = resolveSpeedTierDefault(
    info,
    saved?.speedTier,
    effectiveModelId
  );
  const staleModel = hasStaleModelDefault(info, saved?.modelId);
  const stalePermission = hasStalePermissionDefault(
    info,
    saved?.permissionMode
  );
  const staleReasoningEffort = hasStaleReasoningEffort(
    info,
    saved?.reasoningEffort,
    effectiveModelId
  );
  const staleSpeedTier = hasStaleSpeedTier(
    info,
    saved?.speedTier,
    effectiveModelId
  );
  const stalePersonality = hasStalePersonalityDefault(
    info,
    saved?.personality,
    effectiveModelId
  );
  const hasSavedOverride =
    !!saved?.modelId ||
    !!saved?.reasoningEffort ||
    !!saved?.speedTier ||
    !!saved?.permissionMode ||
    !!saved?.personality;

  return (
    <section
      className="border-t border-[var(--color-line)]"
      data-testid={`harness-defaults-${testIdPrefix}`}
    >
      <div className="flex items-center justify-between gap-4 pt-7">
        <div className="flex items-center gap-2">
          <h2
            className="font-serif text-xl text-[var(--color-fg)]"
            data-settings-anchor
            data-settings-anchor-depth="2"
          >
            {info.label}
          </h2>
          <span
            className={`rounded-full px-2 py-0.5 text-meta ${
              info.available
                ? "bg-[var(--color-ok-wash)] text-[var(--color-ok)]"
                : "bg-[var(--color-warn-wash)] text-[var(--color-warn)]"
            }`}
          >
            {info.available ? "Available" : "Unavailable"}
          </span>
        </div>
        {hasSavedOverride && (
          <button
            type="button"
            onClick={() => {
              resetProvider(providerId);
              onSaved();
            }}
            className="shrink-0 text-secondary font-medium text-[var(--color-accent)] hover:underline"
            data-testid={`reset-harness-defaults-${testIdPrefix}`}
          >
            Reset
          </button>
        )}
      </div>
      <p className="mt-1 max-w-2xl text-content leading-5 text-[var(--color-fg-soft)]">
        Defaults for new {info.label} chats. Running and resumed sessions keep
        their existing configuration.
      </p>

      {!info.available && info.unavailable_reason && (
        <p
          className="mt-4 rounded-[var(--radius-md)] border border-[var(--color-warn)]/30 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]"
          data-testid={`harness-unavailable-${testIdPrefix}`}
        >
          {info.unavailable_reason}
        </p>
      )}

      <div className="mt-4 divide-y divide-[var(--color-line)]">
        <SettingRow
          label="Default model"
          description="Used when a new chat does not choose a model."
        >
          <Select
            aria-label={`${info.label} default model`}
            data-testid={`${testIdPrefix}-default-model`}
            value={saved?.modelId ?? ""}
            onChange={(event) => {
              setModelDefault(providerId, event.target.value || null);
              onSaved();
            }}
            disabled={!info.available || info.models.length === 0}
            options={[
              {
                value: "",
                label: `Provider default${
                  effectiveModelId
                    ? ` (${modelLabel(info, effectiveModelId)})`
                    : ""
                }`,
              },
              ...(staleModel
                ? [
                    {
                      value: saved?.modelId ?? "",
                      label: `Unavailable: ${saved?.modelId}`,
                    },
                  ]
                : []),
              ...info.models.map((model) => ({
                value: model.id,
                label: `${model.label}${
                  model.id === info.default_model_id ? " (harness default)" : ""
                }`,
              })),
            ]}
          />
          {staleModel && (
            <p className="mt-1 text-secondary text-[var(--color-warn)]">
              Saved model is unavailable; new chats use{" "}
              {modelLabel(info, effectiveModelId)}.
            </p>
          )}
        </SettingRow>

        {(speedTiers.length > 1 || staleSpeedTier) && (
          <SettingRow
            label="Speed tier"
            description="Controls whether a new chat uses the standard or fast provider path."
          >
            <Select
              aria-label={`${info.label} speed tier`}
              data-testid={`${testIdPrefix}-default-speed-tier`}
              value={saved?.speedTier ?? ""}
              onChange={(event) => {
                setSpeedTierDefault(providerId, event.target.value || null);
                onSaved();
              }}
              disabled={!info.available}
              options={[
                {
                  value: "",
                  label: `Provider default${
                    effectiveSpeedTier
                      ? ` (${speedTiers.find((tier) => tier.id === effectiveSpeedTier)?.label ?? effectiveSpeedTier})`
                      : ""
                  }`,
                },
                ...(staleSpeedTier
                  ? [
                      {
                        value: saved?.speedTier ?? "",
                        label: `Unavailable: ${saved?.speedTier}`,
                      },
                    ]
                  : []),
                ...speedTiers.map((tier) => ({
                  value: tier.id,
                  label: `${tier.label}${tier.is_default ? " (harness default)" : ""}`,
                })),
              ]}
            />
            {staleSpeedTier && (
              <p className="mt-1 text-secondary text-[var(--color-warn)]">
                Saved speed tier is unavailable for the selected model; new
                chats use the provider default.
              </p>
            )}
          </SettingRow>
        )}

        <SettingRow
          label={info.harness === "claude" ? "Output style" : "Personality"}
          description={
            info.harness === "claude"
              ? "Changes how new Claude sessions communicate; resumed sessions keep their existing style."
              : "Changes how a supported Codex model communicates in new sessions."
          }
        >
          <Select
            aria-label={`${info.label} ${info.harness === "claude" ? "output style" : "personality"}`}
            data-testid={`${testIdPrefix}-default-personality`}
            value={saved?.personality ?? ""}
            onChange={(event) => {
              setPersonalityDefault(providerId, event.target.value || null);
              onSaved();
            }}
            disabled={!info.available || personalityOptions.length === 0}
            options={[
              {
                value: "",
                label: `Provider default${
                  effectivePersonality
                    ? ` (${personalityLabel(info, effectivePersonality)})`
                    : ""
                }`,
              },
              ...(stalePersonality
                ? [
                    {
                      value: saved?.personality ?? "",
                      label: `Unavailable: ${saved?.personality}`,
                    },
                  ]
                : []),
              ...personalityOptions.map((option) => ({
                value: option.id,
                label: `${option.label}${option.is_default ? " (harness default)" : ""}`,
              })),
            ]}
          />
          {stalePersonality && (
            <p className="mt-1 text-secondary text-[var(--color-warn)]">
              Saved {info.harness === "claude" ? "style" : "personality"} is
              unavailable; new chats use the provider default.
            </p>
          )}
          {!info.available && personalityOptions.length === 0 && (
            <p className="mt-1 text-secondary text-[var(--color-fg-mute)]">
              Unavailable until this harness is installed and its capabilities
              are discovered.
            </p>
          )}
        </SettingRow>

        {info.reasoning_efforts.length > 0 && (
          <SettingRow
            label="Reasoning effort"
            description="Controls how much reasoning a new chat can use."
          >
            <Select
              aria-label={`${info.label} reasoning effort`}
              data-testid={`${testIdPrefix}-default-reasoning-effort`}
              value={saved?.reasoningEffort ?? ""}
              onChange={(event) => {
                setReasoningEffortDefault(
                  providerId,
                  event.target.value || null
                );
                onSaved();
              }}
              disabled={!info.available || reasoningEfforts.length === 0}
              options={[
                {
                  value: "",
                  label: `Provider default${
                    effectiveReasoningEffort
                      ? ` (${reasoningEfforts.find((effort) => effort.id === effectiveReasoningEffort)?.label ?? effectiveReasoningEffort})`
                      : ""
                  }`,
                },
                ...(staleReasoningEffort
                  ? [
                      {
                        value: saved?.reasoningEffort ?? "",
                        label: `Unavailable: ${saved?.reasoningEffort}`,
                      },
                    ]
                  : []),
                ...reasoningEfforts.map((effort) => ({
                  value: effort.id,
                  label: `${effort.label}${
                    effort.id === info.default_reasoning_effort
                      ? " (harness default)"
                      : ""
                  }`,
                })),
              ]}
            />
            {staleReasoningEffort && (
              <p className="mt-1 text-secondary text-[var(--color-warn)]">
                Saved effort is unavailable for the selected model; new chats
                use the provider default.
              </p>
            )}
          </SettingRow>
        )}

        <SettingRow
          label="Permission policy"
          description="Controls how tool and file-change requests are handled."
        >
          <Select
            aria-label={`${info.label} default permission`}
            data-testid={`${testIdPrefix}-default-permission`}
            value={saved?.permissionMode ?? ""}
            onChange={(event) => {
              setPermissionDefault(
                providerId,
                (event.target.value || null) as PermissionMode | null
              );
              onSaved();
            }}
            disabled={!info.available || permissionModes.length === 0}
            options={[
              {
                value: "",
                label: `Provider default${
                  effectivePermissionMode
                    ? ` (${permissionLabel(info, effectivePermissionMode)})`
                    : ""
                }`,
              },
              ...(stalePermission
                ? [
                    {
                      value: saved?.permissionMode ?? "",
                      label: `Unavailable: ${saved?.permissionMode}`,
                    },
                  ]
                : []),
              ...permissionModes.map((mode) => ({
                value: mode.id,
                label: `${mode.label}${
                  mode.is_default ? " (harness default)" : ""
                }`,
              })),
            ]}
          />
          {stalePermission && (
            <p className="mt-1 text-secondary text-[var(--color-warn)]">
              Saved policy is unavailable; new chats use{" "}
              {permissionLabel(info, effectivePermissionMode)}.
            </p>
          )}
        </SettingRow>
      </div>
    </section>
  );
}

const UPDATE_COMPONENTS: ReadonlyArray<{
  key: GuiUpdateComponentKey;
  label: string;
  aliases: string[];
}> = [
  { key: "gui", label: "Vertebrae GUI", aliases: ["gui", "vertebrae gui"] },
  { key: "cli", label: "vtb CLI", aliases: ["cli", "vtb", "vtb cli"] },
  {
    key: "daemon",
    label: "vtb-daemon",
    aliases: ["daemon", "vtb-daemon"],
  },
  { key: "gate", label: "vtb-gate", aliases: ["gate", "vtb-gate"] },
  { key: "scorer", label: "vtb-scorer", aliases: ["scorer", "vtb-scorer"] },
];

const NOT_PROVIDED = "Not provided";

function releaseNotes(update: GuiUpdateInfo): string | null {
  const notes = update.releaseNotes ?? update.notes;
  return notes && notes.trim().length > 0 ? notes : null;
}

function publicationDate(update: GuiUpdateInfo): string | null {
  return update.date ?? update.publishedAt ?? update.published_at ?? null;
}

function componentInfo(
  update: GuiUpdateInfo,
  key: GuiUpdateComponentKey,
  aliases: string[]
): GuiUpdateComponentInfo | undefined {
  const components = update.components;
  if (!components) return undefined;
  if (Array.isArray(components)) {
    const accepted = new Set(aliases.map((alias) => alias.toLowerCase()));
    return components.find((component) =>
      [component.key, component.name]
        .filter((value): value is string => Boolean(value))
        .some((value) => accepted.has(value.toLowerCase()))
    );
  }
  return components[key];
}

function componentRow(
  update: GuiUpdateInfo,
  item: (typeof UPDATE_COMPONENTS)[number]
) {
  const info = componentInfo(update, item.key, item.aliases);
  const currentVersion =
    info?.currentVersion ??
    info?.current_version ??
    (item.key === "gui" ? update.currentVersion : NOT_PROVIDED);
  const targetVersion =
    info?.targetVersion ??
    info?.target_version ??
    info?.version ??
    update.version;
  const status = info?.status
    ? formatUpdateStatus(info.status)
    : info
      ? "Ready"
      : "Metadata unavailable";

  return { currentVersion, info, status, targetVersion };
}

function formatUpdateStatus(status: string): string {
  return status
    .replace(/[-_]+/g, " ")
    .replace(/\b\w/g, (character) => character.toUpperCase());
}

function hasAvailableUpdate(state: GuiUpdateState): boolean {
  return (
    state.available !== null &&
    state.status !== "current" &&
    state.status !== "unavailable"
  );
}

function channelLabel(channel: GuiUpdateChannel): string {
  return channel === "master" ? "master (edge)" : "release (stable)";
}

function channelStateFor(state: GuiUpdateState, channel: GuiUpdateChannel) {
  const channelState = state.channels[channel];
  // Keep Settings fixtures and older persisted state useful while the first
  // multi-channel check has not populated the per-channel map yet.
  if (
    channel === state.selectedChannel &&
    state.available &&
    state.status !== "unavailable"
  ) {
    return {
      ...channelState,
      available: true,
      update: state.available,
      currentVersion: state.currentVersion,
    };
  }
  return channelState;
}

function UpdateChannelSelector({ state }: { state: GuiUpdateState }) {
  const selectedChannel = state.selectedChannel ?? GUI_UPDATE_CHANNEL;
  const selectedState = channelStateFor(state, selectedChannel);

  return (
    <div
      className="mt-8 border-y border-[var(--color-line)]"
      data-testid="settings-update-channel-selector"
    >
      <SettingRow
        label="Update channel"
        description="Choose which signed release stream Vertebrae should show. A channel is selectable only when its release metadata can be verified."
      >
        <Select
          aria-label="Update channel"
          data-testid="settings-update-channel"
          value={selectedChannel}
          onChange={(event) =>
            selectGuiUpdateChannel(event.target.value as GuiUpdateChannel)
          }
          options={GUI_UPDATE_CHANNELS.map((channel) => {
            const channelState = channelStateFor(state, channel);
            return {
              value: channel,
              label: channelState.available
                ? channelLabel(channel)
                : `${channelLabel(channel)} (unavailable)`,
              disabled: !channelState.available,
            };
          })}
        />
        {!selectedState.available && selectedState.error && (
          <p
            className="mt-2 text-secondary text-[var(--color-warn)]"
            data-testid="settings-update-channel-unavailable"
            role="status"
          >
            {channelLabel(selectedChannel)} is unavailable:{" "}
            {selectedState.error}
          </p>
        )}
      </SettingRow>
    </div>
  );
}

function UpdateStateMessage({
  children,
  intent,
  testId,
  busy = false,
}: {
  children: ReactNode;
  intent: "status" | "alert";
  testId: string;
  busy?: boolean;
}) {
  return (
    <div
      className={[
        "mt-8 rounded-[var(--radius-md)] border p-5 text-content",
        intent === "alert"
          ? "border-[var(--color-err)]/30 bg-[var(--color-err-wash)] text-[var(--color-err)]"
          : "border-dashed border-[var(--color-line-strong)] text-[var(--color-fg-mute)]",
      ].join(" ")}
      data-testid={testId}
      role={intent === "alert" ? "alert" : "status"}
      aria-busy={busy}
    >
      {children}
    </div>
  );
}

function UpdateApplyStatus({ apply }: { apply: GuiUpdateApplyState }) {
  if (apply.status === "idle") return null;
  if (apply.status === "applying") {
    return (
      <UpdateStateMessage intent="status" testId="settings-update-applying">
        Applying the approved signed release. Components are being downloaded,
        verified, and activated in order…
      </UpdateStateMessage>
    );
  }
  if (apply.status === "error") {
    return (
      <UpdateStateMessage intent="alert" testId="settings-update-apply-error">
        The update could not be applied: {apply.message}
      </UpdateStateMessage>
    );
  }

  const result = apply.result;
  if (!result) return null;
  const failed =
    apply.status === "partial_failure" || apply.status === "retryable_failure";
  const relaunchAvailable =
    !failed && result.state === "deferred_relaunch" && !result.restart_forced;

  return (
    <section
      className="mt-8 rounded-[var(--radius-md)] border border-[var(--color-line-strong)] bg-[var(--color-bg-1)] p-5"
      data-testid={
        failed
          ? apply.status === "retryable_failure"
            ? "settings-update-retry"
            : "settings-update-partial-failure"
          : "settings-update-result"
      }
      role={failed ? "alert" : "status"}
    >
      <p className="t-label text-[var(--color-fg-mute)]">
        {failed ? "Update needs attention" : "Update complete"}
      </p>
      <p className="mt-2 text-content leading-6 text-[var(--color-fg-soft)]">
        {failed
          ? (result.recovery_action ??
            "The previous active components were preserved. You can retry after correcting the release.")
          : "The approved release was applied without forcing a restart."}
      </p>
      <ul
        className="mt-4 divide-y divide-[var(--color-line)] rounded-[var(--radius-sm)] border border-[var(--color-line)]"
        data-testid="settings-update-progress"
      >
        {result.progress.map((component) => (
          <li
            className="flex items-center justify-between gap-3 px-3 py-2 text-secondary"
            key={component.component}
          >
            <span className="font-mono text-[var(--color-fg)]">
              {component.component}
            </span>
            <span className="text-right text-[var(--color-fg-mute)]">
              {component.state.replace(/_/g, " ")} — {component.message}
            </span>
          </li>
        ))}
      </ul>
      {relaunchAvailable && (
        <div className="mt-4 flex flex-wrap items-center justify-between gap-3 border-t border-[var(--color-line)] pt-4">
          <span className="text-secondary text-[var(--color-fg-mute)]">
            The new GUI will take effect after a relaunch.
          </span>
          <Button
            variant="secondary"
            data-testid="settings-update-relaunch"
            onClick={() => {
              void relaunchGuiApplication();
            }}
          >
            Relaunch GUI
          </Button>
        </div>
      )}
    </section>
  );
}

function imageDigest(imageRef: string): string {
  const digest = imageRef.split("@sha256:")[1];
  return digest ? `sha256:${digest.slice(0, 12)}…` : imageRef;
}

function backendImageTimestamp(timestamp: string | null | undefined): string {
  if (!timestamp) return NOT_PROVIDED;
  const date = new Date(timestamp);
  if (Number.isNaN(date.getTime())) return timestamp;
  return `${date.toISOString().slice(0, 16).replace("T", " ")} UTC`;
}

function LocalBackendUpdateApplyStatus({
  apply,
}: {
  apply: LocalBackendUpdateApplyState;
}) {
  if (apply.status === "idle") return null;
  if (apply.status === "applying") {
    return (
      <UpdateStateMessage
        intent="status"
        testId="settings-local-backend-update-applying"
      >
        Applying the approved local backend update. Existing backend data will
        be preserved.
      </UpdateStateMessage>
    );
  }
  if (apply.status === "error") {
    return (
      <UpdateStateMessage
        intent="alert"
        testId="settings-local-backend-update-error"
      >
        The local backend update could not be applied: {apply.message}
      </UpdateStateMessage>
    );
  }

  return (
    <UpdateStateMessage
      intent="status"
      testId="settings-local-backend-update-result"
    >
      The local backend was updated to {apply.result.version} (
      {apply.result.build}).
    </UpdateStateMessage>
  );
}

function LocalBackendAdoptionStatus({
  adoption,
}: {
  adoption: LocalBackendAdoptionState;
}) {
  if (adoption.status === "idle") return null;
  if (adoption.status === "adopting") {
    return (
      <UpdateStateMessage
        intent="status"
        testId="settings-local-backend-adoption-progress"
        busy
      >
        <span className="inline-flex items-center gap-2">
          <span
            className="inline-block h-3 w-3 animate-spin rounded-full border-2 border-current border-t-transparent"
            aria-hidden="true"
          />
          {adoption.message ??
            "Adopting the existing local backend. Its PostgreSQL 17 volume and account/token will be preserved while the backend container is reconciled…"}
        </span>
      </UpdateStateMessage>
    );
  }
  if (adoption.status === "error") {
    return (
      <UpdateStateMessage
        intent="alert"
        testId="settings-local-backend-adoption-error"
      >
        Backend adoption failed: {adoption.message}
      </UpdateStateMessage>
    );
  }

  return (
    <UpdateStateMessage
      intent="status"
      testId="settings-local-backend-adoption-result"
    >
      {adoption.message}
    </UpdateStateMessage>
  );
}

function LocalBackendAdoptionSection({
  message,
  adoption,
  onAdopt,
}: {
  message: string | null;
  adoption: LocalBackendAdoptionState;
  onAdopt: () => void;
}) {
  const adopting = adoption.status === "adopting";
  const canRetry = adoption.status !== "error" || adoption.retryable;
  return (
    <article
      className="mt-7 rounded-[var(--radius-lg)] border border-[var(--color-warn)]/40 bg-[var(--color-warn-wash)] p-5 sm:p-6"
      data-testid="settings-local-backend-adoption"
    >
      <div className="flex flex-col gap-4 sm:flex-row sm:items-start sm:justify-between">
        <div>
          <p className="t-label text-[var(--color-warn)]">
            Existing local backend detected
          </p>
          <h3 className="mt-2 font-serif text-2xl text-[var(--color-fg)]">
            Adopt this backend in Vertebrae
          </h3>
        </div>
        <Button
          variant="primary"
          onClick={onAdopt}
          disabled={adopting || !canRetry}
          data-testid="settings-adopt-local-backend"
        >
          {adopting
            ? "Adopting…"
            : adoption.status === "error"
              ? canRetry
                ? "Retry adoption"
                : "Adoption needs attention"
              : "Adopt existing backend"}
        </Button>
      </div>
      <div className="mt-5 space-y-2 text-content leading-6 text-[var(--color-fg-soft)]">
        <p>
          Adoption preserves the existing PostgreSQL 17 volume, database
          account, and configured API token. It may reconcile the backend
          container so Vertebrae can manage the existing service.
        </p>
        {message && <p>{message}</p>}
      </div>
      <LocalBackendAdoptionStatus adoption={adoption} />
    </article>
  );
}

function LocalBackendAdoptionRecovery({
  diagnostic,
  checking,
  onCheckAgain,
}: {
  diagnostic: GuiUpdateState["localBackend"]["diagnostic"];
  checking: boolean;
  onCheckAgain: () => void;
}) {
  return (
    <UpdateStateMessage
      intent="alert"
      testId="settings-local-backend-adoption-recovery"
    >
      <p className="font-medium">Local backend adoption needs recovery.</p>
      <p className="mt-2 leading-6">
        {diagnostic?.message ??
          "The existing backend could not be adopted safely. Resolve the reported condition and check again."}
      </p>
      <Button
        className="mt-4"
        variant="secondary"
        onClick={onCheckAgain}
        disabled={checking}
        data-testid="settings-local-backend-check-again"
      >
        {checking ? "Checking…" : "Check again"}
      </Button>
    </UpdateStateMessage>
  );
}

function AdoptLocalBackendDialog({
  message,
  onConfirm,
  onClose,
}: {
  message: string | null;
  onConfirm: () => void;
  onClose: () => void;
}) {
  return (
    <Modal
      open
      onClose={onClose}
      title="Confirm local backend adoption"
      variant="sheet"
      className="max-w-[calc(100vw-2rem)]"
    >
      <div className="space-y-5">
        <p className="text-content leading-6 text-[var(--color-fg-soft)]">
          This is an explicit adoption of the existing backend. Vertebrae will
          preserve the PostgreSQL 17 volume, database account, and configured
          API token. It may reconcile the Docker container, but it will not
          initialize a project, reseed data, or replace/delete the volume.
        </p>
        {message && (
          <p className="rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 text-content leading-6 text-[var(--color-fg-soft)]">
            {message}
          </p>
        )}
        <div className="flex flex-col-reverse gap-2 border-t border-[var(--color-line)] pt-4 sm:flex-row sm:justify-end">
          <Button
            variant="ghost"
            onClick={onClose}
            data-testid="settings-adopt-local-backend-cancel"
          >
            Cancel
          </Button>
          <Button
            variant="primary"
            onClick={onConfirm}
            data-testid="settings-adopt-local-backend-confirm"
          >
            Confirm adoption
          </Button>
        </div>
      </div>
    </Modal>
  );
}

function ReviewLocalBackendUpdateDialog({
  update,
  onApprove,
  onClose,
}: {
  update: LocalBackendUpdateInfo;
  onApprove: (update: LocalBackendUpdateInfo) => void;
  onClose: () => void;
}) {
  return (
    <Modal
      open
      onClose={onClose}
      title="Review local backend update"
      variant="sheet"
      className="max-w-[calc(100vw-2rem)]"
    >
      <div className="space-y-5">
        <p className="text-content leading-6 text-[var(--color-fg-soft)]">
          Review the verified local backend release before approving it. No
          Docker image will be downloaded or restarted until you approve.
        </p>
        <dl className="grid gap-3 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 sm:grid-cols-2">
          <div>
            <dt className="text-secondary text-[var(--color-fg-mute)]">Channel</dt>
            <dd className="mt-1 text-content text-[var(--color-fg)]">
              {channelLabel(update.channel)}
            </dd>
          </div>
          <div>
            <dt className="text-secondary text-[var(--color-fg-mute)]">
              Target version
            </dt>
            <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
              {update.version}
            </dd>
          </div>
          <div>
            <dt className="text-secondary text-[var(--color-fg-mute)]">Build</dt>
            <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
              {update.build}
            </dd>
          </div>
          <div>
            <dt className="text-secondary text-[var(--color-fg-mute)]">
              Image digest
            </dt>
            <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
              {imageDigest(update.imageRef)}
            </dd>
          </div>
          <div>
            <dt className="text-secondary text-[var(--color-fg-mute)]">Published</dt>
            <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
              {backendImageTimestamp(update.generatedAt)}
            </dd>
          </div>
        </dl>
        <div className="flex flex-col-reverse gap-2 border-t border-[var(--color-line)] pt-4 sm:flex-row sm:justify-end">
          <Button
            variant="ghost"
            onClick={onClose}
            data-testid="settings-review-local-backend-update-cancel"
          >
            Cancel
          </Button>
          <Button
            variant="primary"
            onClick={() => {
              onApprove(update);
              onClose();
            }}
            data-testid="settings-review-local-backend-update-approve"
          >
            Approve backend update
          </Button>
        </div>
      </div>
    </Modal>
  );
}

function LocalBackendUpdateSection({
  update,
  onReview,
}: {
  update: LocalBackendUpdateInfo;
  onReview: () => void;
}) {
  return (
    <article
      className="mt-7 rounded-[var(--radius-lg)] border border-[var(--color-line-strong)] bg-[var(--color-bg-1)] p-5 sm:p-6"
      data-testid="settings-local-backend-update-card"
    >
      <div className="flex flex-col gap-4 sm:flex-row sm:items-start sm:justify-between">
        <div>
          <p className="t-label text-[var(--color-accent)]">
            Local backend update available
          </p>
          <h2 className="mt-2 font-serif text-2xl text-[var(--color-fg)]">
            Backend {update.version}
          </h2>
        </div>
        <Button
          variant="primary"
          onClick={onReview}
          data-testid="settings-review-local-backend-update"
        >
          Review backend update
        </Button>
      </div>
      <dl className="mt-6 grid gap-4 border-y border-[var(--color-line)] py-4 sm:grid-cols-4">
        <div className="min-w-0">
          <dt className="text-secondary text-[var(--color-fg-mute)]">Channel</dt>
          <dd className="mt-1 text-content text-[var(--color-fg)]">
            {channelLabel(update.channel)}
          </dd>
        </div>
        <div className="min-w-0">
          <dt className="text-secondary text-[var(--color-fg-mute)]">Current image</dt>
          <dd className="mt-1 break-all font-mono text-content text-[var(--color-fg)]">
            {imageDigest(update.currentImageRef)}
          </dd>
        </div>
        <div className="min-w-0">
          <dt className="text-secondary text-[var(--color-fg-mute)]">Build</dt>
          <dd className="mt-1 break-all font-mono text-content text-[var(--color-fg)]">
            {update.build}
          </dd>
        </div>
        <div className="min-w-0">
          <dt className="text-secondary text-[var(--color-fg-mute)]">
            Current published
          </dt>
          <dd className="mt-1 break-all font-mono text-content text-[var(--color-fg)]">
            {backendImageTimestamp(update.currentImageCreatedAt)}
          </dd>
        </div>
        <div className="min-w-0">
          <dt className="text-secondary text-[var(--color-fg-mute)]">
            Target published
          </dt>
          <dd className="mt-1 break-all font-mono text-content text-[var(--color-fg)]">
            {backendImageTimestamp(update.generatedAt)}
          </dd>
        </div>
      </dl>
    </article>
  );
}

function UpdateComponents({ update }: { update: GuiUpdateInfo }) {
  return (
    <section
      className="mt-7 border-t border-[var(--color-line)] pt-5"
      aria-labelledby="settings-update-components-heading"
      data-testid="settings-update-components"
    >
      <div className="flex items-baseline justify-between gap-3">
        <h3
          id="settings-update-components-heading"
          className="t-label text-[var(--color-fg-mute)]"
        >
          Components
        </h3>
        <span className="text-secondary text-[var(--color-fg-mute)]">
          Current → target
        </span>
      </div>
      <ul className="mt-3 divide-y divide-[var(--color-line)] rounded-[var(--radius-md)] border border-[var(--color-line)]">
        {UPDATE_COMPONENTS.map((item) => {
          const row = componentRow(update, item);
          return (
            <li
              key={item.key}
              className="grid gap-2 px-4 py-3 sm:grid-cols-[minmax(0,1fr)_auto_auto] sm:items-center sm:gap-5"
              data-testid={`settings-update-component-${item.key}`}
            >
              <span className="font-medium text-[var(--color-fg)]">
                {item.label}
              </span>
              <span className="font-mono text-secondary text-[var(--color-fg-soft)]">
                {row.currentVersion} → {row.targetVersion}
              </span>
              <span className="text-secondary text-[var(--color-fg-mute)]">
                {row.status}
              </span>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

function ReviewUpdateDialog({
  update,
  stale,
  onApprove,
  onClose,
}: {
  update: GuiUpdateInfo;
  stale: boolean;
  onApprove?: (update: GuiUpdateInfo) => void;
  onClose: () => void;
}) {
  const verification = update.verification;
  const hasComponentMetadata = Boolean(
    update.components &&
    (Array.isArray(update.components)
      ? update.components.length > 0
      : Object.keys(update.components).length > 0)
  );

  return (
    <Modal
      open
      onClose={onClose}
      title="Review update"
      variant="sheet"
      className="max-w-[calc(100vw-2rem)]"
    >
      <div className="space-y-5">
        <div>
          <p className="text-content leading-6 text-[var(--color-fg-soft)]">
            Review the verified release before approving it. This screen does
            not download, install, restart, or relaunch anything.
          </p>
          {stale && (
            <p
              className="mt-3 rounded-[var(--radius-md)] border border-[var(--color-warn)]/30 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]"
              data-testid="settings-review-stale"
              role="status"
            >
              The last check failed. These details are from the last verified
              release and may need to be checked again before applying.
            </p>
          )}
        </div>

        <dl className="grid gap-3 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 sm:grid-cols-2">
          <div>
            <dt className="text-secondary text-[var(--color-fg-mute)]">
              Current version
            </dt>
            <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
              {update.currentVersion}
            </dd>
          </div>
          <div>
            <dt className="text-secondary text-[var(--color-fg-mute)]">
              Target version
            </dt>
            <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
              {update.version}
            </dd>
          </div>
          <div>
            <dt className="text-secondary text-[var(--color-fg-mute)]">Channel</dt>
            <dd className="mt-1 text-content text-[var(--color-fg)]">
              {update.channel ?? GUI_UPDATE_CHANNEL}
            </dd>
          </div>
          <div>
            <dt className="text-secondary text-[var(--color-fg-mute)]">Build</dt>
            <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
              {update.build ?? NOT_PROVIDED}
            </dd>
          </div>
        </dl>

        <section
          className="border-t border-[var(--color-line)] pt-5"
          aria-labelledby="settings-update-preflight-heading"
        >
          <h3
            id="settings-update-preflight-heading"
            className="t-label text-[var(--color-fg-mute)]"
          >
            Preflight and verification
          </h3>
          <dl className="mt-3 divide-y divide-[var(--color-line)] rounded-[var(--radius-md)] border border-[var(--color-line)]">
            <div className="flex items-center justify-between gap-4 px-4 py-3">
              <dt className="text-content text-[var(--color-fg-soft)]">Signature</dt>
              <dd className="text-right text-content text-[var(--color-ok)]">
                {verification?.signature ??
                  "Verified by signed updater metadata"}
              </dd>
            </div>
            <div className="flex items-center justify-between gap-4 px-4 py-3">
              <dt className="text-content text-[var(--color-fg-soft)]">Preflight</dt>
              <dd className="text-right text-content text-[var(--color-ok)]">
                {verification?.preflight ?? "Ready for review"}
              </dd>
            </div>
            <div className="flex items-center justify-between gap-4 px-4 py-3">
              <dt className="text-content text-[var(--color-fg-soft)]">
                Compatibility
              </dt>
              <dd className="text-right text-content text-[var(--color-fg)]">
                {verification?.compatibility ?? "Not provided"}
              </dd>
            </div>
            <div className="flex items-center justify-between gap-4 px-4 py-3">
              <dt className="text-content text-[var(--color-fg-soft)]">
                Component metadata
              </dt>
              <dd className="text-right text-content text-[var(--color-fg)]">
                {verification?.componentManifest ??
                  (hasComponentMetadata ? "Available" : "Not available")}
              </dd>
            </div>
          </dl>
        </section>

        <div className="flex flex-col-reverse gap-2 border-t border-[var(--color-line)] pt-4 sm:flex-row sm:justify-end">
          <Button
            variant="ghost"
            onClick={onClose}
            data-testid="settings-review-update-cancel"
          >
            Cancel
          </Button>
          <Button
            variant="primary"
            onClick={() => {
              onApprove?.(update);
              onClose();
            }}
            data-testid="settings-review-update-approve"
          >
            Approve update
          </Button>
        </div>
      </div>
    </Modal>
  );
}

function BackendCurrentDetails({ state }: { state: GuiUpdateState }) {
  const backend = state.localBackend;
  return (
    <dl
      className="mt-5 grid gap-4 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 sm:grid-cols-4"
      data-testid="settings-backend-current"
    >
      <div className="min-w-0">
        <dt className="text-secondary text-[var(--color-fg-mute)]">Current version</dt>
        <dd className="mt-1 break-all font-mono text-content text-[var(--color-fg)]">
          {backend.currentVersion ?? NOT_PROVIDED}
        </dd>
      </div>
      <div className="min-w-0">
        <dt className="text-secondary text-[var(--color-fg-mute)]">Image</dt>
        <dd className="mt-1 break-all font-mono text-content text-[var(--color-fg)]">
          {backend.currentImageRef
            ? imageDigest(backend.currentImageRef)
            : NOT_PROVIDED}
        </dd>
      </div>
      <div className="min-w-0">
        <dt className="text-secondary text-[var(--color-fg-mute)]">Build</dt>
        <dd className="mt-1 break-all font-mono text-content text-[var(--color-fg)]">
          {backend.currentBuild ?? NOT_PROVIDED}
        </dd>
      </div>
      <div className="min-w-0">
        <dt className="text-secondary text-[var(--color-fg-mute)]">Published</dt>
        <dd className="mt-1 break-all font-mono text-content text-[var(--color-fg)]">
          {backendImageTimestamp(backend.currentImageCreatedAt)}
        </dd>
      </div>
    </dl>
  );
}

function FrontendUpdatesSection({
  state,
  onReview,
}: {
  state: GuiUpdateState;
  onReview: () => void;
}) {
  const update = state.available;
  const showRelease = update !== null && hasAvailableUpdate(state);
  const stale = state.status === "error" || state.status === "stale";
  const notes = update ? releaseNotes(update) : null;
  const apply = state.apply ?? { status: "idle" as const };

  return (
    <section
      data-testid="settings-frontend-updates"
      aria-labelledby="settings-frontend-updates-heading"
    >
      <h2
        id="settings-frontend-updates-heading"
        data-settings-anchor
        className="font-serif text-2xl text-[var(--color-fg)]"
      >
        Frontend
      </h2>
      <dl
        className="mt-5 grid gap-4 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 sm:grid-cols-2"
        data-testid="settings-frontend-current"
      >
        <div>
          <dt className="text-secondary text-[var(--color-fg-mute)]">
            Current version
          </dt>
          <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
            {state.currentVersion ?? NOT_PROVIDED}
          </dd>
        </div>
        <div>
          <dt className="text-secondary text-[var(--color-fg-mute)]">Channel</dt>
          <dd className="mt-1 text-content text-[var(--color-fg)]">
            {channelLabel(state.selectedChannel ?? GUI_UPDATE_CHANNEL)}
          </dd>
        </div>
      </dl>

      {apply.status !== "idle" && <UpdateApplyStatus apply={apply} />}
      {showRelease && update ? (
        <div className="mt-6" data-testid="settings-updates-available">
          {stale && (
            <p
              className="mb-4 rounded-[var(--radius-md)] border border-[var(--color-warn)]/30 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]"
              data-testid="settings-updates-stale"
              role="status"
            >
              The last check failed. Showing the last verified release.
            </p>
          )}
          {state.checking && (
            <p
              className="mb-4 text-secondary text-[var(--color-fg-mute)]"
              data-testid="settings-updates-checking"
              role="status"
            >
              Checking for a newer signed release…
            </p>
          )}
          <article
            className="rounded-[var(--radius-lg)] border border-[var(--color-line-strong)] bg-[var(--color-bg-1)] p-5 sm:p-6"
            data-testid="settings-update-card"
          >
            <div className="flex flex-col gap-4 sm:flex-row sm:items-start sm:justify-between">
              <div>
                <p className="t-label text-[var(--color-accent)]">
                  Frontend release available
                </p>
                <h3 className="mt-2 font-serif text-2xl text-[var(--color-fg)]">
                  Vertebrae {update.version}
                </h3>
              </div>
              <Button
                variant="primary"
                onClick={onReview}
                data-testid="settings-review-update"
              >
                Review update
              </Button>
            </div>

            <dl className="mt-6 grid gap-4 border-y border-[var(--color-line)] py-4 sm:grid-cols-4">
              <div>
                <dt className="text-secondary text-[var(--color-fg-mute)]">Channel</dt>
                <dd className="mt-1 text-content text-[var(--color-fg)]">
                  {update.channel ?? GUI_UPDATE_CHANNEL}
                </dd>
              </div>
              <div>
                <dt className="text-secondary text-[var(--color-fg-mute)]">Version</dt>
                <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
                  {update.version}
                </dd>
              </div>
              <div>
                <dt className="text-secondary text-[var(--color-fg-mute)]">Build</dt>
                <dd className="mt-1 font-mono text-content text-[var(--color-fg)]">
                  {update.build ?? NOT_PROVIDED}
                </dd>
              </div>
              <div>
                <dt className="text-secondary text-[var(--color-fg-mute)]">
                  Published
                </dt>
                <dd className="mt-1 text-content text-[var(--color-fg)]">
                  {publicationDate(update) ?? NOT_PROVIDED}
                </dd>
              </div>
            </dl>

            <section
              className="border-t border-[var(--color-line)] pt-5"
              aria-labelledby="settings-release-notes-heading"
              data-testid="settings-release-notes"
            >
              <h3
                id="settings-release-notes-heading"
                className="t-label text-[var(--color-fg-mute)]"
              >
                Release notes
              </h3>
              <p className="mt-3 whitespace-pre-wrap text-content leading-6 text-[var(--color-fg-soft)]">
                {notes ?? "No release notes were provided for this release."}
              </p>
            </section>

            <UpdateComponents update={update} />
          </article>
        </div>
      ) : state.checking || state.status === "checking" ? (
        <UpdateStateMessage intent="status" testId="settings-updates-loading">
          Checking for signed updates…
        </UpdateStateMessage>
      ) : state.status === "error" ? (
        <UpdateStateMessage intent="alert" testId="settings-updates-failed">
          The update check failed.
        </UpdateStateMessage>
      ) : state.status === "unavailable" || state.status === "idle" ? (
        <UpdateStateMessage
          intent="status"
          testId="settings-updates-unavailable"
        >
          Signed update information is not available yet.
        </UpdateStateMessage>
      ) : (
        <UpdateStateMessage intent="status" testId="settings-updates-current">
          Frontend is up to date. No verified release is available.
        </UpdateStateMessage>
      )}
    </section>
  );
}

function BackendUpdatesSection({
  state,
  onReview,
  onAdopt,
  onCheckAgain,
}: {
  state: GuiUpdateState;
  onReview: () => void;
  onAdopt: () => void;
  onCheckAgain: () => void;
}) {
  const backend = state.localBackend;
  const management =
    backend.management === "not_configured" && backend.configured
      ? "managed_local"
      : backend.management;
  const backendApply = backend.apply;

  return (
    <section
      className="border-t border-[var(--color-line)] pt-8"
      data-testid="settings-backend-updates"
      aria-labelledby="settings-backend-updates-heading"
    >
      <h2
        id="settings-backend-updates-heading"
        data-settings-anchor
        className="font-serif text-2xl text-[var(--color-fg)]"
      >
        Backend
      </h2>
      {management === "external" ? (
        <>
          <BackendCurrentDetails state={state} />
          <UpdateStateMessage
            intent="status"
            testId="settings-backend-external"
          >
            This backend is managed externally, so the app cannot update it
            automatically.
          </UpdateStateMessage>
        </>
      ) : management === "adoptable_legacy" ? (
        <LocalBackendAdoptionSection
          message={backend.adoptionMessage}
          adoption={backend.adoption}
          onAdopt={onAdopt}
        />
      ) : management === "adoption_recovery_required" ? (
        <LocalBackendAdoptionRecovery
          diagnostic={backend.diagnostic}
          checking={backend.checking}
          onCheckAgain={onCheckAgain}
        />
      ) : management === "managed_local" ? (
        <>
          <BackendCurrentDetails state={state} />
          <LocalBackendAdoptionStatus adoption={backend.adoption} />
          {backendApply.status !== "idle" && (
            <LocalBackendUpdateApplyStatus apply={backendApply} />
          )}
          {backend.error && (
            <UpdateStateMessage
              intent="alert"
              testId="settings-local-backend-updates-failed"
            >
              The local backend update check failed: {backend.error}
            </UpdateStateMessage>
          )}
          {backend.update ? (
            <LocalBackendUpdateSection
              update={backend.update}
              onReview={onReview}
            />
          ) : backendApply.status === "idle" && !backend.error ? (
            <UpdateStateMessage
              intent="status"
              testId="settings-backend-current-status"
            >
              The local backend is up to date.
            </UpdateStateMessage>
          ) : null}
        </>
      ) : (
        <UpdateStateMessage
          intent="status"
          testId="settings-backend-not-configured"
        >
          No backend is configured.
        </UpdateStateMessage>
      )}
    </section>
  );
}

function UpdatesSection({
  state,
  onReview,
  onReviewBackend,
  onAdoptBackend,
  onCheckBackend,
}: {
  state: GuiUpdateState;
  onReview: () => void;
  onReviewBackend: () => void;
  onAdoptBackend: () => void;
  onCheckBackend: () => void;
}) {
  return (
    <div className="mt-8 space-y-8" data-testid="settings-updates">
      <FrontendUpdatesSection state={state} onReview={onReview} />
      <BackendUpdatesSection
        state={state}
        onReview={onReviewBackend}
        onAdopt={onAdoptBackend}
        onCheckAgain={onCheckBackend}
      />
    </div>
  );
}

type SettingsSection =
  | "chat"
  | "appearance"
  | "code_editor"
  | "updates"
  | ConfigSection;

const SETTINGS_COPY: Record<
  SettingsSection,
  { title: string; description: string }
> = {
  chat: {
    title: "Chat",
    description:
      "Chat sessions are agent runs. These settings apply to new sessions; open and resumed sessions keep the configuration they started with.",
  },
  appearance: {
    title: "Appearance",
    description: "Choose how Vertebrae should look across the application.",
  },
  code_editor: {
    title: "Diffs & code editor",
    description:
      "Configure code and diff presentation, file links and inline code discussions.",
  },
  updates: {
    title: "Updates",
    description:
      "Review signed release metadata before deciding whether to approve an update.",
  },
  providers: {
    title: "Providers & Models",
    description:
      "Configure the providers and models available on this machine.",
  },
  connection: {
    title: "Connection",
    description: "Manage the backend connection saved on this machine.",
  },
  decision_model: {
    title: "Decision Model",
    description:
      "Choose a model for background decisions about tool edits, worktrees and session context.",
  },
  observability: {
    title: "Observability",
    description: "Choose which telemetry Vertebrae sends to your collector.",
  },
};

export interface SettingsPageProps {
  /** Optional test/integration hook; the default action applies the approved release. */
  onApproveUpdate?: (update: GuiUpdateInfo) => void;
  onApproveLocalBackendUpdate?: (update: LocalBackendUpdateInfo) => void;
}

export function SettingsPage({
  onApproveUpdate,
  onApproveLocalBackendUpdate,
}: SettingsPageProps = {}) {
  useShellHeader("Settings");
  const settingsContentRef = useRef<HTMLElement>(null);
  const providerSettingsRevision = useUIStore(
    (state) => state.chrome.revision
  );
  const [catalog, setCatalog] = useState<LocalChatHarnessCatalog | null>(null);
  const [externalEditors, setExternalEditors] = useState<LocalFileEditor[]>([]);
  const [externalEditorsLoading, setExternalEditorsLoading] = useState(false);
  const [externalEditorsError, setExternalEditorsError] = useState<
    string | null
  >(null);
  const [error, setError] = useState<string | null>(null);
  const [isLoading, setIsLoading] = useState(true);
  const [savedFeedback, setSavedFeedback] = useState(false);
  const [activeSection, setActiveSection] = useState<SettingsSection>("chat");
  const [configDirty, setConfigDirty] = useState(false);
  const [configBusy, setConfigBusy] = useState(false);
  const [pendingSection, setPendingSection] = useState<SettingsSection | null>(
    null
  );
  const selectSection = (section: SettingsSection) => {
    if (section === activeSection || configBusy) return;
    if (configDirty) setPendingSection(section);
    else setActiveSection(section);
  };
  const [reviewOpen, setReviewOpen] = useState(false);
  const [localBackendReviewOpen, setLocalBackendReviewOpen] = useState(false);
  const [localBackendAdoptionReviewOpen, setLocalBackendAdoptionReviewOpen] =
    useState(false);
  const updateState = useGuiUpdateStore();
  const storageWarning = useLocalChatDefaultsStore(
    (state) => state.storageWarning
  );
  const defaultProvider = useLocalChatDefaultsStore(
    (state) => state.defaultProvider
  );
  const setDefaultProvider = useLocalChatDefaultsStore(
    (state) => state.setDefaultProvider
  );
  const theme = usePreferencesStore((state) => state.theme);
  const setTheme = usePreferencesStore((state) => state.setTheme);
  const textSize = usePreferencesStore((state) => state.textSize);
  const setTextSize = usePreferencesStore((state) => state.setTextSize);
  const typePairing = usePreferencesStore((state) => state.typePairing);
  const setTypePairing = usePreferencesStore((state) => state.setTypePairing);
  const useCustomTypeface = usePreferencesStore((state) => state.useCustomTypeface);
  const selectCustomTypeface = usePreferencesStore((state) => state.selectCustomTypeface);
  const customTypefaceBase = usePreferencesStore((state) => state.customTypefaceBase);
  const customTypefaces = usePreferencesStore((state) => state.customTypefaces);
  const accent = usePreferencesStore((state) => state.accent);
  const setAccent = usePreferencesStore((state) => state.setAccent);
  const thinkingIndicatorStyle = usePreferencesStore(
    (state) => state.thinkingIndicatorStyle
  );
  const setThinkingIndicatorStyle = usePreferencesStore(
    (state) => state.setThinkingIndicatorStyle
  );
  const externalEditor = usePreferencesStore((state) => state.externalEditor);
  const setExternalEditor = usePreferencesStore((state) => state.setExternalEditor);
  const providerSections = useMemo(
    () =>
      catalog
        ? catalog.providers.flatMap((provider) => {
            const info = providerHarnessInfo(catalog, provider);
            return info ? [{ provider, info }] : [];
          })
        : [],
    [catalog]
  );
  const availableProviders = useMemo(
    () => catalog?.providers.filter((provider) => provider.available) ?? [],
    [catalog]
  );
  const effectiveDefaultProvider = catalog
    ? resolveDefaultProvider(catalog, defaultProvider?.id)
    : null;
  const externalEditorOptions = useMemo(() => {
    const configuredEditorIsMissing =
      externalEditor.length > 0 &&
      !externalEditors.some((editor) => editor.id === externalEditor);
    return [
      { value: "", label: "System default" },
      ...(configuredEditorIsMissing
        ? [
            {
              value: externalEditor,
              label: externalEditorsLoading
                ? "Configured editor"
                : "Configured editor (unavailable)",
            },
          ]
        : []),
      ...externalEditors.map((editor) => ({
        value: editor.id,
        label: editor.name,
      })),
    ];
  }, [externalEditor, externalEditors, externalEditorsLoading]);
  const updateIsAvailable =
    hasAvailableUpdate(updateState) || updateState.localBackend.update !== null;
  const approveUpdate =
    onApproveUpdate ??
    ((update: GuiUpdateInfo) => void applyApprovedGuiUpdate(update));
  const approveLocalBackendUpdate =
    onApproveLocalBackendUpdate ??
    ((update: LocalBackendUpdateInfo) =>
      void applyApprovedLocalBackendUpdate(update));

  useEffect(() => {
    if (!savedFeedback) return;
    const timeout = window.setTimeout(() => setSavedFeedback(false), 1200);
    return () => window.clearTimeout(timeout);
  }, [savedFeedback]);

  useEffect(() => {
    let cancelled = false;
    setIsLoading(true);
    void commands
      .getSupportedLocalChatHarnesses()
      .then((result) => {
        if (cancelled) return;
        if (result.status === "ok") {
          setCatalog(result.data);
          setError(null);
        } else {
          setError(result.error.message);
        }
      })
      .catch((reason) => {
        if (!cancelled) {
          setError(
            reason instanceof Error
              ? reason.message
              : "Could not load harness capabilities."
          );
        }
      })
      .finally(() => {
        if (!cancelled) setIsLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [providerSettingsRevision]);

  useEffect(() => {
    if (activeSection !== "code_editor") return;

    let cancelled = false;
    setExternalEditorsLoading(true);
    setExternalEditorsError(null);
    void commands
      .getLocalFileEditors()
      .then((result) => {
        if (cancelled) return;
        if (result.status === "ok") {
          setExternalEditors(result.data);
          setExternalEditorsError(null);
        } else {
          setExternalEditors([]);
          setExternalEditorsError(result.error.message);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setExternalEditors([]);
          setExternalEditorsError("Could not load installed applications.");
        }
      })
      .finally(() => {
        if (!cancelled) setExternalEditorsLoading(false);
      });

    return () => {
      cancelled = true;
    };
  }, [activeSection]);

  useEffect(() => {
    let cancelled = false;
    let unlisten: (() => void) | undefined;
    void events.localBackendProgressEvent
      .listen((event) => {
        if (cancelled) return;
        useGuiUpdateStore.setState((state) => {
          if (state.localBackend.adoption.status !== "adopting") return state;
          return {
            ...state,
            localBackend: {
              ...state.localBackend,
              adoption: {
                status: "adopting",
                stage: event.payload.stage,
                message: event.payload.message,
              },
            },
          };
        });
      })
      .then((cleanup) => {
        if (cancelled) cleanup();
        else unlisten = cleanup;
      });

    return () => {
      cancelled = true;
      unlisten?.();
    };
  }, []);

  const fileLinkSettings = (
    <div className="mt-8 border-t border-[var(--color-line)]">
      <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>
        File links
      </p>
      <SettingRow
        label="Open files with"
        description="Choose an installed app or editor command. This applies to every chat file link and ticket code reference."
      >
        <div>
          <Select
            aria-label="Open files with"
            data-testid="settings-external-editor"
            value={externalEditor}
            onChange={(event) => {
              setExternalEditor(event.target.value);
              setSavedFeedback(true);
            }}
            disabled={externalEditorsLoading}
            options={externalEditorOptions}
          />
          {externalEditorsError && (
            <p
              className="mt-2 text-secondary text-[var(--color-warn)]"
              role="status"
              data-testid="settings-external-editor-error"
            >
              {externalEditorsError}
            </p>
          )}
        </div>
      </SettingRow>
    </div>
  );

  return (
    <main
      className="flex h-full min-h-0 flex-col overflow-hidden lg:flex-row"
      data-testid="settings-page"
    >
      <aside
        className="split-nav shrink-0 px-3 py-5 lg:w-60 lg:px-3 lg:py-8"
        aria-label="Settings sections"
      >
        <p className="split-nav-title">Settings</p>
        <SettingsNavTree<SettingsSection>
          activeSection={activeSection}
          onSelect={selectSection}
          contentRef={settingsContentRef}
          groups={[
            {
              label: "General",
              items: [
                { section: "chat", label: "Chat", testId: "settings-nav-chat" },
                {
                  section: "appearance",
                  label: "Appearance",
                  testId: "settings-nav-appearance",
                },
                {
                  section: "code_editor",
                  label: "Diffs & code editor",
                  testId: "settings-nav-code-editor",
                },
              ],
            },
            {
              label: "Models",
              items: [
                {
                  section: "providers",
                  label: "Providers & Models",
                  testId: "settings-nav-providers",
                },
                {
                  section: "decision_model",
                  label: "Decision Model",
                  testId: "settings-nav-decision_model",
                },
              ],
            },
            {
              label: "System",
              items: [
                {
                  section: "connection",
                  label: "Connection",
                  testId: "settings-nav-connection",
                },
                {
                  section: "updates",
                  label: "Updates",
                  testId: "settings-nav-updates",
                  trailing: updateIsAvailable ? (
                    <span aria-label="1 update available">
                      <Badge
                        count={1}
                        intent="accent"
                        testId="settings-nav-updates-badge"
                      />
                    </span>
                  ) : undefined,
                },
                {
                  section: "observability",
                  label: "Observability",
                  testId: "settings-nav-observability",
                },
              ],
            },
          ]}
        />
      </aside>

      <section
        ref={settingsContentRef}
        className="split-main min-w-0 flex-1 overflow-y-auto px-6 py-8 lg:px-12 lg:py-10"
      >
        <div className="mx-auto max-w-4xl">
          <header className="flex items-start justify-between gap-4 border-b border-[var(--color-line)] pb-7">
            <div className="max-w-2xl">
              <h1 className="font-serif text-4xl text-[var(--color-fg)]">
                {SETTINGS_COPY[activeSection].title}
              </h1>
              <p className="mt-3 text-content leading-7 text-[var(--color-fg-soft)]">
                {SETTINGS_COPY[activeSection].description}
              </p>
            </div>
            <SaveIndicator visible={savedFeedback} />
          </header>

          {(activeSection === "decision_model" ||
            activeSection === "providers" ||
            activeSection === "connection" ||
            activeSection === "observability") && (
            <SharedConfigSettings
              key={activeSection}
              section={activeSection}
              onDirty={setConfigDirty}
              onBusy={setConfigBusy}
            />
          )}
          {activeSection === "providers" && <VertebraeModelSettings />}
          <Modal
            open={pendingSection !== null}
            onClose={() => setPendingSection(null)}
            title="Unsaved settings"
          >
            <p className="mb-5 text-content">
              Discard your unsaved settings changes and switch sections?
            </p>
            <div className="flex gap-3">
              <Button onClick={() => setPendingSection(null)}>
                Keep editing
              </Button>
              <Button
                variant="danger"
                onClick={() => {
                  if (pendingSection) setActiveSection(pendingSection);
                  setConfigDirty(false);
                  setPendingSection(null);
                }}
              >
                Discard and switch
              </Button>
            </div>
          </Modal>
          {activeSection === "chat" && storageWarning && (
            <p
              className="mt-4 rounded-[var(--radius-md)] border border-[var(--color-warn)]/30 bg-[var(--color-warn-wash)] px-3 py-2 text-secondary text-[var(--color-warn)]"
              role="status"
              data-testid="settings-storage-warning"
            >
              {storageWarning}
            </p>
          )}

          {activeSection === "appearance" ? (
            <div className="mt-8 border-t border-[var(--color-line)]">
              <SettingRow
                anchor
                label="Theme"
                description="Choose whether Vertebrae follows the system, light, or dark appearance."
              >
                <Select
                  aria-label="Theme"
                  data-testid="settings-theme"
                  value={theme}
                  onChange={(event) => {
                    setTheme(event.target.value as "light" | "dark" | "system");
                    setSavedFeedback(true);
                  }}
                  options={[
                    { value: "system", label: "System" },
                    { value: "light", label: "Light" },
                    { value: "dark", label: "Dark" },
                  ]}
                />
              </SettingRow>
              <div className="border-b border-[var(--color-line)] py-5">
                <p className="text-content font-medium text-[var(--color-fg)]" data-settings-anchor>
                  Accent
                </p>
                <p className="mb-3 mt-1 text-content text-[var(--color-fg-mute)]">
                  Marks selection, focus and primary actions.
                </p>
                <div
                  className="accent-swatches"
                  role="radiogroup"
                  aria-label="Accent"
                  data-testid="settings-accent"
                >
                  {ACCENTS.map((option) => (
                    <button
                      key={option.value}
                      type="button"
                      role="radio"
                      aria-checked={accent === option.value}
                      aria-label={option.label}
                      title={option.description}
                      className="accent-swatch"
                      data-accent={option.value}
                      onClick={() => {
                        setAccent(option.value);
                        setSavedFeedback(true);
                      }}
                    >
                      <span aria-hidden="true" className="accent-swatch-chip" />
                      <span className="accent-swatch-label">{option.label}</span>
                    </button>
                  ))}
                </div>
              </div>
              <SettingRow
                anchor
                label="Text size"
                description="Scales all text in the app."
              >
                <Select
                  aria-label="Text size"
                  value={typeof textSize === "number" ? "custom" : textSize}
                  onChange={(event) => {
                    const next = event.target.value;
                    setTextSize(
                      next === "custom"
                        ? textSizePercent(textSize)
                        : resolveTextSize(next)
                    );
                    setSavedFeedback(true);
                  }}
                  options={[
                    ...TEXT_SIZE_PRESETS.map(({ value, label, percent }) => ({
                      value,
                      label: `${label} · ${percent}%`,
                    })),
                    { value: "custom", label: typeof textSize === "number" ? `Custom · ${textSize}%` : "Custom" },
                  ]}
                />
                {typeof textSize === "number" && (
                  <CustomTextScale
                    percent={textSize}
                    onChange={(percent) => {
                      setTextSize(percent);
                      setSavedFeedback(true);
                    }}
                  />
                )}
              </SettingRow>
              <div className="mb-2 grid gap-2 rounded-lg bg-bg-2 px-4 py-3" aria-label="Typography preview" role="group">
                <p className="text-content text-fg">What changed in this run?</p>
                <p className="t-prose text-fg-soft">The run paused at review. Two findings need a decision.</p>
                <code className="font-mono text-secondary text-fg-mute">review.ts</code>
              </div>
              <div className="border-b border-[var(--color-line)] py-5">
                <p className="text-content font-medium text-[var(--color-fg)]" data-settings-anchor>
                  Typeface
                </p>
                <p className="mb-3 mt-1 text-content text-[var(--color-fg-mute)]">
                  Each pairing sets the UI, reading text (chat replies,
                  descriptions), titles and code.
                </p>
                <div
                  className="type-cards"
                  role="radiogroup"
                  aria-label="Typeface"
                  data-testid="settings-typeface"
                >
                  {TYPE_PAIRINGS.map((pairing) => (
                    <button
                      key={pairing.value}
                      type="button"
                      role="radio"
                      aria-checked={!useCustomTypeface && typePairing === pairing.value}
                      aria-label={pairing.label}
                      title={pairing.description}
                      className="type-card"
                      data-type={pairing.value}
                      onClick={() => {
                        setTypePairing(pairing.value);
                        setSavedFeedback(true);
                      }}
                    >
                      <span className="type-card-display">
                        {pairing.label}
                      </span>
                    </button>
                  ))}
                  <button
                    type="button"
                    role="radio"
                    aria-label="Custom typefaces"
                    aria-checked={useCustomTypeface}
                    className="type-card"
                    onClick={() => {
                      selectCustomTypeface();
                      setSavedFeedback(true);
                    }}
                  >
                    <span className="type-card-display">Custom</span>
                    <span className="text-secondary text-fg-soft">
                      Based on {TYPE_PAIRINGS.find(({ value }) => value === (customTypefaceBase ?? typePairing))?.label}
                    </span>
                    {TYPEFACE_ROLES.map(({ id, label }) => {
                      const name = customTypefaces[id];
                      return name && (
                        <span key={id} className="truncate text-secondary text-fg-mute" title={name}>
                          {label} · {name}
                        </span>
                      );
                    })}
                  </button>
                </div>
                {useCustomTypeface && <CustomTypefaceSettings onSaved={() => setSavedFeedback(true)} />}
              </div>
            </div>
          ) : activeSection === "code_editor" ? (
            <>
              <CodeAppearanceSettings onSaved={() => setSavedFeedback(true)} />
              <DiffSettings onSaved={() => setSavedFeedback(true)} />
              {fileLinkSettings}
              <InlineDiscussionSettings
                catalog={isLoading || error ? null : catalog}
                onSaved={() => setSavedFeedback(true)}
              />
              {error && (
                <p role="alert" data-testid="settings-error">
                  {error}
                </p>
              )}
            </>
          ) : activeSection === "updates" ? (
            <>
              <UpdateChannelSelector state={updateState} />
              <UpdatesSection
                state={updateState}
                onReview={() => {
                  if (
                    updateState.available &&
                    hasAvailableUpdate(updateState)
                  ) {
                    setReviewOpen(true);
                  }
                }}
                onReviewBackend={() => {
                  if (updateState.localBackend.update) {
                    setLocalBackendReviewOpen(true);
                  }
                }}
                onAdoptBackend={() => {
                  if (
                    updateState.localBackend.management === "adoptable_legacy"
                  ) {
                    setLocalBackendAdoptionReviewOpen(true);
                  }
                }}
                onCheckBackend={() => {
                  void refreshLocalBackendUpdateState();
                }}
              />
            </>
          ) : activeSection === "chat" ? (
            <>
              <div className="mt-8 border-t border-[var(--color-line)]">
                <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>
                  Waiting state
                </p>
                <SettingRow
                  label="Thinking indicator"
                  description="Shimmer is a calm sweep of light; Uplink and Assembler animate a sci-fi status phrase."
                >
                  <Select
                    aria-label="Thinking indicator"
                    data-testid="settings-thinking-indicator"
                    value={thinkingIndicatorStyle}
                    onChange={(event) => {
                      setThinkingIndicatorStyle(
                        event.target.value as ThinkingIndicatorStyle
                      );
                      setSavedFeedback(true);
                    }}
                    options={THINKING_LINE_VARIANTS.map((variant) => ({
                      value: variant.id,
                      label: variant.name,
                    }))}
                  />
                </SettingRow>
              </div>
              <GateSteeringSettings onSaved={() => setSavedFeedback(true)} />

              {isLoading ? (
                <div
                  className="mt-8 text-content text-[var(--color-fg-mute)]"
                  role="status"
                >
                  Loading harness capabilities…
                </div>
              ) : error ? (
                <div
                  className="mt-8 rounded-[var(--radius-md)] border border-[var(--color-err)]/30 bg-[var(--color-err-wash)] p-4 text-content text-[var(--color-err)]"
                  role="alert"
                  data-testid="settings-error"
                >
                  {error}
                </div>
              ) : providerSections.length === 0 ? (
                <div className="mt-8 rounded-[var(--radius-md)] border border-dashed border-[var(--color-line-strong)] p-6 text-content text-[var(--color-fg-mute)]">
                  No local chat harnesses are available.
                </div>
              ) : (
                <div className="mt-8">
                  <div className="border-t border-[var(--color-line)]">
                    <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>
                      New sessions
                    </p>
                    <SettingRow
                      label="Default provider"
                      description="The provider used for every new chat session. Custom providers come from [providers.<id>] in config.toml."
                    >
                      <Select
                        aria-label="Default provider"
                        data-testid="default-harness"
                        value={effectiveDefaultProvider?.id ?? ""}
                        onChange={(event) => {
                          const provider = availableProviders.find(
                            (candidate) => candidate.id === event.target.value
                          );
                          setDefaultProvider(
                            provider
                              ? { id: provider.id, harness: provider.harness }
                              : null
                          );
                          setSavedFeedback(true);
                        }}
                        disabled={availableProviders.length === 0}
                        options={availableProviders.map((provider) => ({
                          value: provider.id,
                          label: `${provider.label}${
                            provider.id === catalog?.default_provider
                              ? " (provider default)"
                              : ""
                          }`,
                        }))}
                      />
                    </SettingRow>
                  </div>

                  <div className="mt-5">
                    <p className="mb-2 t-label text-[var(--color-fg-mute)]" data-settings-anchor>
                      Harness defaults
                    </p>
                    <div className="space-y-7">
                      {providerSections.map(({ provider, info }) => (
                        <HarnessDefaultsSection
                          provider={provider}
                          info={info}
                          key={provider.id}
                          onSaved={() => setSavedFeedback(true)}
                        />
                      ))}
                    </div>
                  </div>
                </div>
              )}
            </>
          ) : null}
        </div>
      </section>
      {reviewOpen &&
        updateState.available &&
        hasAvailableUpdate(updateState) && (
          <ReviewUpdateDialog
            update={updateState.available}
            stale={
              updateState.status === "error" || updateState.status === "stale"
            }
            onApprove={approveUpdate}
            onClose={() => setReviewOpen(false)}
          />
        )}
      {localBackendReviewOpen && updateState.localBackend.update && (
        <ReviewLocalBackendUpdateDialog
          update={updateState.localBackend.update}
          onApprove={approveLocalBackendUpdate}
          onClose={() => setLocalBackendReviewOpen(false)}
        />
      )}
      {localBackendAdoptionReviewOpen && (
        <AdoptLocalBackendDialog
          message={updateState.localBackend.adoptionMessage}
          onConfirm={() => {
            setLocalBackendAdoptionReviewOpen(false);
            void adoptLocalBackend();
          }}
          onClose={() => setLocalBackendAdoptionReviewOpen(false)}
        />
      )}
    </main>
  );
}
