import { lazy, Suspense, useMemo } from "react";
import type { LocalChatHarnessCatalog, LocalFileEditor } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { Select } from "../../components/atoms/Select";
import { InlineDiscussionSettings } from "../../components/settings/InlineDiscussionSettings";
import { MarkdownContent } from "../../components/shared/MarkdownContent";
import { useIsLightTheme } from "../../hooks/useTheme";
import { usePreferencesStore } from "../../stores/preferencesStore";
import {
  codeThemesFor,
  DIFF_CHOICES,
  INLINE_CODE_BACKGROUNDS,
  INLINE_CODE_FOREGROUNDS,
  inlineCodeColorValue,
  resolveCodeTheme,
  resolveDiffPreferences,
  type ColorScheme,
  type DiffPreferences,
} from "../../utils/codeAppearance";
import { SettingRow } from "./SettingsPrimitives";

const PatchFiles = lazy(() => import("../../components/thread/toolChange/PatchFiles"));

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
  light: "Syntax colors for chat code blocks and diffs. Vertebrae is light, so light themes are listed; dark appearance keeps its own choice.",
};

type DiffChoiceKey = keyof typeof DIFF_CHOICES;

const DIFF_CHOICE_ROWS: { key: DiffChoiceKey; label: string; description: string }[] = [
  { key: "diffStyle", label: "Diff layout", description: "Show changes in one column or old and new side by side." },
  { key: "diffIndicators", label: "Change markers", description: "How added and removed lines are marked in the gutter." },
  { key: "lineDiffType", label: "Inline changes", description: "Highlight the exact words or characters that changed within a line." },
  { key: "overflow", label: "Long lines", description: "Scroll long lines horizontally or wrap them." },
  { key: "hunkSeparators", label: "Hunk separators", description: "What appears between separate groups of changes." },
];

const DIFF_TOGGLE_ROWS: { key: "lineNumbers" | "backgrounds"; label: string; description: string }[] = [
  { key: "lineNumbers", label: "Diff line numbers", description: "Show old and new line numbers beside each line." },
  { key: "backgrounds", label: "Change backgrounds", description: "Tint added and removed lines in addition to their markers." },
];

function inlineColorOptions(
  options: readonly { id: string; label: string; value: string }[],
  defaultLabel = "Hearth default",
  showSwatches = false
) {
  return [
    { value: "", label: defaultLabel, ...(showSwatches ? { swatch: "var(--color-accent)" } : {}) },
    ...options.map((o) => ({ value: o.id, label: o.label, ...(showSwatches ? { swatch: o.value } : {}) })),
  ];
}

function CodeAppearanceSettings({ onSaved }: { onSaved: () => void }) {
  const codeThemeDark = usePreferencesStore((s) => s.codeThemeDark);
  const codeThemeLight = usePreferencesStore((s) => s.codeThemeLight);
  const scheme: ColorScheme = useIsLightTheme() ? "light" : "dark";
  const activeTheme = scheme === "light" ? codeThemeLight : codeThemeDark;
  const setCodeTheme = usePreferencesStore((s) => s.setCodeTheme);
  const foreground = usePreferencesStore((s) => s.inlineCodeForeground);
  const setForeground = usePreferencesStore((s) => s.setInlineCodeForeground);
  const background = usePreferencesStore((s) => s.inlineCodeBackground);
  const setBackground = usePreferencesStore((s) => s.setInlineCodeBackground);
  const resetInlineCodeStyle = usePreferencesStore((s) => s.resetInlineCodeStyle);

  const fgVal = inlineCodeColorValue(INLINE_CODE_FOREGROUNDS, foreground) ? (foreground ?? "") : "";
  const bgVal = inlineCodeColorValue(INLINE_CODE_BACKGROUNDS, background) ? (background ?? "") : "";

  return (
    <div className="mt-8 border-t border-[var(--color-line)]">
      <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>Code</p>
      <SettingRow label="Code theme" description={CODE_THEME_DESCRIPTIONS[scheme]}>
        <Select
          key={scheme}
          aria-label="Code theme"
          data-testid="settings-code-theme"
          data-scheme={scheme}
          value={resolveCodeTheme(activeTheme, scheme)}
          onChange={(e) => { setCodeTheme(scheme, e.target.value); onSaved(); }}
          options={codeThemesFor(scheme).map((t) => ({ value: t.name, label: t.label }))}
        />
      </SettingRow>
      <SettingRow label="Inline code text" description="Text color for inline code, file references and links in chat.">
        <Select
          aria-label="Inline code text"
          data-testid="settings-inline-code-foreground"
          value={fgVal}
          onChange={(e) => { setForeground(e.target.value || null); onSaved(); }}
          options={inlineColorOptions(INLINE_CODE_FOREGROUNDS, "App accent (default)", true)}
        />
      </SettingRow>
      <SettingRow label="Inline code background" description="Background for inline code and file references in chat.">
        <div className="flex items-center gap-2">
          <Select
            aria-label="Inline code background"
            data-testid="settings-inline-code-background"
            value={bgVal}
            onChange={(e) => { setBackground(e.target.value || null); onSaved(); }}
            options={inlineColorOptions(INLINE_CODE_BACKGROUNDS)}
          />
          <Button
            size="sm"
            variant="ghost"
            data-testid="settings-inline-code-reset"
            disabled={!fgVal && !bgVal}
            onClick={() => { resetInlineCodeStyle(); onSaved(); }}
          >
            Reset
          </Button>
        </div>
      </SettingRow>
      <section aria-label="Code preview" className="mb-4 rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-1)] p-4 text-content text-[var(--color-fg)]" data-testid="settings-code-preview">
        <MarkdownContent text={CODE_PREVIEW_MARKDOWN} />
      </section>
    </div>
  );
}

function DiffSettings({ onSaved }: { onSaved: () => void }) {
  const stored = usePreferencesStore((s) => s.diffPreferences);
  const setDiffPreferences = usePreferencesStore((s) => s.setDiffPreferences);
  const resetDiffPreferences = usePreferencesStore((s) => s.resetDiffPreferences);
  const prefs = resolveDiffPreferences(stored);
  const update = (change: Partial<DiffPreferences>) => { setDiffPreferences(change); onSaved(); };

  return (
    <div className="mt-8 border-t border-[var(--color-line)]">
      <div className="flex items-center justify-between pt-5">
        <p className="t-label text-[var(--color-fg-mute)]" data-settings-anchor>Diffs</p>
        <Button
          size="sm"
          variant="ghost"
          data-testid="settings-diff-reset"
          disabled={JSON.stringify(prefs) === JSON.stringify(resolveDiffPreferences(undefined))}
          onClick={() => { resetDiffPreferences(); onSaved(); }}
        >
          Reset diff options
        </Button>
      </div>
      {DIFF_CHOICE_ROWS.map((row) => (
        <SettingRow key={row.key} label={row.label} description={row.description}>
          <Select
            aria-label={row.label}
            data-testid={`settings-diff-${row.key}`}
            value={prefs[row.key]}
            onChange={(e) => { update({ [row.key]: e.target.value } as Partial<DiffPreferences>); }}
            options={DIFF_CHOICES[row.key].map((c) => ({ value: c.value, label: c.label }))}
          />
        </SettingRow>
      ))}
      {DIFF_TOGGLE_ROWS.map((row) => (
        <SettingRow key={row.key} label={row.label} description={row.description}>
          <Select
            aria-label={row.label}
            data-testid={`settings-diff-${row.key}`}
            value={prefs[row.key] ? "on" : "off"}
            onChange={(e) => { update({ [row.key]: e.target.value === "on" }); }}
            options={[{ value: "on", label: "Shown" }, { value: "off", label: "Hidden" }]}
          />
        </SettingRow>
      ))}
      <section aria-label="Diff preview" className="mb-4 overflow-hidden rounded-[var(--radius-md)] border border-border/50" data-testid="settings-diff-preview">
        <Suspense fallback={<div className="px-3 py-3 font-mono text-meta text-fg-mute">Loading diff preview…</div>}>
          <PatchFiles patch={DIFF_PREVIEW_PATCH} />
        </Suspense>
      </section>
    </div>
  );
}

export function CodeEditorSection({
  catalog,
  isLoading,
  error,
  externalEditors,
  externalEditorsLoading,
  externalEditorsError,
  onSaved,
}: {
  catalog: LocalChatHarnessCatalog | null;
  isLoading: boolean;
  error: string | null;
  externalEditors: LocalFileEditor[];
  externalEditorsLoading: boolean;
  externalEditorsError: string | null;
  onSaved: () => void;
}) {
  const externalEditor = usePreferencesStore((s) => s.externalEditor);
  const setExternalEditor = usePreferencesStore((s) => s.setExternalEditor);

  const editorOptions = useMemo(() => {
    const missing = externalEditor.length > 0 && !externalEditors.some((e) => e.id === externalEditor);
    return [
      { value: "", label: "System default" },
      ...(missing ? [{ value: externalEditor, label: externalEditorsLoading ? "Configured editor" : "Configured editor (unavailable)" }] : []),
      ...externalEditors.map((e) => ({ value: e.id, label: e.name })),
    ];
  }, [externalEditor, externalEditors, externalEditorsLoading]);

  return (
    <>
      <CodeAppearanceSettings onSaved={onSaved} />
      <DiffSettings onSaved={onSaved} />
      <div className="mt-8 border-t border-[var(--color-line)]">
        <p className="pt-5 t-label text-[var(--color-fg-mute)]" data-settings-anchor>File links</p>
        <SettingRow label="Open files with" description="Choose an installed app or editor command. This applies to every chat file link and ticket code reference.">
          <div>
            <Select
              aria-label="Open files with"
              data-testid="settings-external-editor"
              value={externalEditor}
              onChange={(e) => { setExternalEditor(e.target.value); onSaved(); }}
              disabled={externalEditorsLoading}
              options={editorOptions}
            />
            {externalEditorsError && (
              <p className="mt-2 text-secondary text-[var(--color-warn)]" role="status" data-testid="settings-external-editor-error">
                {externalEditorsError}
              </p>
            )}
          </div>
        </SettingRow>
      </div>
      <InlineDiscussionSettings catalog={isLoading || error ? null : catalog} onSaved={onSaved} />
      {error && <p role="alert" data-testid="settings-error">{error}</p>}
    </>
  );
}
