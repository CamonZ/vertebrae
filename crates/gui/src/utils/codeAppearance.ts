import { ACCENTS } from "./accents";

export type ColorScheme = "dark" | "light";

export interface CodeTheme {
  name: string;
  label: string;
  scheme: ColorScheme;
}

const RAW_CODE_THEMES: readonly [string, string, ColorScheme][] = [
  ["andromeeda", "Andromeeda", "dark"],
  ["aurora-x", "Aurora X", "dark"],
  ["ayu-dark", "Ayu Dark", "dark"],
  ["ayu-mirage", "Ayu Mirage", "dark"],
  ["ayu-light", "Ayu Light", "light"],
  ["catppuccin-frappe", "Catppuccin Frappé", "dark"],
  ["catppuccin-macchiato", "Catppuccin Macchiato", "dark"],
  ["catppuccin-mocha", "Catppuccin Mocha", "dark"],
  ["catppuccin-latte", "Catppuccin Latte", "light"],
  ["dark-plus", "Dark+ (VS Code)", "dark"],
  ["light-plus", "Light+ (VS Code)", "light"],
  ["dracula", "Dracula", "dark"],
  ["dracula-soft", "Dracula Soft", "dark"],
  ["everforest-dark", "Everforest Dark", "dark"],
  ["everforest-light", "Everforest Light", "light"],
  ["github-dark", "GitHub Dark", "dark"],
  ["github-dark-default", "GitHub Dark Default", "dark"],
  ["github-dark-dimmed", "GitHub Dark Dimmed", "dark"],
  ["github-dark-high-contrast", "GitHub Dark High Contrast", "dark"],
  ["github-light", "GitHub Light", "light"],
  ["github-light-default", "GitHub Light Default", "light"],
  ["github-light-high-contrast", "GitHub Light High Contrast", "light"],
  ["gruvbox-dark-hard", "Gruvbox Dark Hard", "dark"],
  ["gruvbox-dark-medium", "Gruvbox Dark Medium", "dark"],
  ["gruvbox-dark-soft", "Gruvbox Dark Soft", "dark"],
  ["gruvbox-light-hard", "Gruvbox Light Hard", "light"],
  ["gruvbox-light-medium", "Gruvbox Light Medium", "light"],
  ["gruvbox-light-soft", "Gruvbox Light Soft", "light"],
  ["horizon", "Horizon", "dark"],
  ["horizon-bright", "Horizon Bright", "light"],
  ["houston", "Houston", "dark"],
  ["kanagawa-dragon", "Kanagawa Dragon", "dark"],
  ["kanagawa-wave", "Kanagawa Wave", "dark"],
  ["kanagawa-lotus", "Kanagawa Lotus", "light"],
  ["laserwave", "LaserWave", "dark"],
  ["material-theme", "Material Theme", "dark"],
  ["material-theme-darker", "Material Theme Darker", "dark"],
  ["material-theme-ocean", "Material Theme Ocean", "dark"],
  ["material-theme-palenight", "Material Theme Palenight", "dark"],
  ["material-theme-lighter", "Material Theme Lighter", "light"],
  ["min-dark", "Min Dark", "dark"],
  ["min-light", "Min Light", "light"],
  ["monokai", "Monokai", "dark"],
  ["night-owl", "Night Owl", "dark"],
  ["night-owl-light", "Night Owl Light", "light"],
  ["nord", "Nord", "dark"],
  ["one-dark-pro", "One Dark Pro", "dark"],
  ["one-light", "One Light", "light"],
  ["pierre-dark", "Pierre Dark", "dark"],
  ["pierre-dark-soft", "Pierre Dark Soft", "dark"],
  ["pierre-dark-vibrant", "Pierre Dark Vibrant", "dark"],
  ["pierre-dark-protanopia-deuteranopia", "Pierre Dark Protanopia & Deuteranopia", "dark"],
  ["pierre-dark-tritanopia", "Pierre Dark Tritanopia", "dark"],
  ["pierre-light", "Pierre Light", "light"],
  ["pierre-light-soft", "Pierre Light Soft", "light"],
  ["pierre-light-vibrant", "Pierre Light Vibrant", "light"],
  ["pierre-light-protanopia-deuteranopia", "Pierre Light Protanopia & Deuteranopia", "light"],
  ["pierre-light-tritanopia", "Pierre Light Tritanopia", "light"],
  ["plastic", "Plastic", "dark"],
  ["poimandres", "Poimandres", "dark"],
  ["red", "Red", "dark"],
  ["rose-pine", "Rosé Pine", "dark"],
  ["rose-pine-moon", "Rosé Pine Moon", "dark"],
  ["rose-pine-dawn", "Rosé Pine Dawn", "light"],
  ["slack-dark", "Slack Dark", "dark"],
  ["slack-ochin", "Slack Ochin", "light"],
  ["snazzy-light", "Snazzy Light", "light"],
  ["solarized-dark", "Solarized Dark", "dark"],
  ["solarized-light", "Solarized Light", "light"],
  ["synthwave-84", "Synthwave '84", "dark"],
  ["tokyo-night", "Tokyo Night", "dark"],
  ["vesper", "Vesper", "dark"],
  ["vitesse-black", "Vitesse Black", "dark"],
  ["vitesse-dark", "Vitesse Dark", "dark"],
  ["vitesse-light", "Vitesse Light", "light"],
];

export const CODE_THEMES: readonly CodeTheme[] = RAW_CODE_THEMES.map(([name, label, scheme]) => ({
  name,
  label,
  scheme,
}));

export const DEFAULT_CODE_THEMES: Record<ColorScheme, string> = {
  dark: "pierre-dark",
  light: "pierre-light",
};

export const codeThemesFor = (scheme: ColorScheme): readonly CodeTheme[] =>
  CODE_THEMES.filter((t) => t.scheme === scheme);

export function resolveCodeTheme(name: string | null | undefined, scheme: ColorScheme): string {
  return name && CODE_THEMES.some((t) => t.name === name && t.scheme === scheme)
    ? name
    : DEFAULT_CODE_THEMES[scheme];
}

export const FALLBACK_SELECTION_BG = "color-mix(in lab, var(--diffs-fg) 25%, transparent)";

export function pierreSelectionCSS(themeSelection: string | null): string {
  const color = themeSelection ?? FALLBACK_SELECTION_BG;
  return `
[data-code] { --diffs-editor-selection-bg: ${color}; }
::selection { background-color: ${color}; }
[data-line-annotation][data-selected-line],
[data-gutter-buffer="annotation"][data-selected-line] {
  background-color: var(--diffs-bg);
}
[data-column-number][data-selected-line] {
  box-shadow: inset 2px 0 0 var(--diff-line-cursor, transparent);
}
`;
}

const themePairs = new Map<string, { dark: string; light: string }>();

export function codeThemePair(
  dark: string | null | undefined,
  light: string | null | undefined
): { dark: string; light: string } {
  const pair = { dark: resolveCodeTheme(dark, "dark"), light: resolveCodeTheme(light, "light") };
  const key = `${pair.dark}\u0000${pair.light}`;
  const cached = themePairs.get(key);
  if (cached) return cached;
  themePairs.set(key, pair);
  return pair;
}

export interface DiffPreferences {
  diffStyle: "unified" | "split";
  diffIndicators: "bars" | "classic" | "none";
  lineDiffType: "word-alt" | "word" | "char" | "none";
  overflow: "scroll" | "wrap";
  hunkSeparators: "line-info" | "line-info-basic" | "metadata" | "simple";
  lineNumbers: boolean;
  backgrounds: boolean;
}

export const DEFAULT_DIFF_PREFERENCES: DiffPreferences = {
  diffStyle: "unified",
  diffIndicators: "bars",
  lineDiffType: "word-alt",
  overflow: "scroll",
  hunkSeparators: "line-info",
  lineNumbers: true,
  backgrounds: true,
};

type DiffChoiceKey = Exclude<keyof DiffPreferences, "lineNumbers" | "backgrounds">;

export const DIFF_CHOICES: {
  [K in DiffChoiceKey]: readonly { value: DiffPreferences[K]; label: string }[];
} = {
  diffStyle: [
    { value: "unified", label: "Unified" },
    { value: "split", label: "Split (side by side)" },
  ],
  diffIndicators: [
    { value: "bars", label: "Bars" },
    { value: "classic", label: "+ and − signs" },
    { value: "none", label: "None" },
  ],
  lineDiffType: [
    { value: "word-alt", label: "Words (joined)" },
    { value: "word", label: "Words" },
    { value: "char", label: "Characters" },
    { value: "none", label: "Off" },
  ],
  overflow: [
    { value: "scroll", label: "Scroll" },
    { value: "wrap", label: "Wrap" },
  ],
  hunkSeparators: [
    { value: "line-info", label: "Unchanged line count" },
    { value: "line-info-basic", label: "Compact line count" },
    { value: "metadata", label: "Hunk header" },
    { value: "simple", label: "Simple divider" },
  ],
};

export function resolveDiffPreferences(stored: unknown): DiffPreferences {
  const source = stored && typeof stored === "object" ? (stored as Record<string, unknown>) : {};
  const resolved = { ...DEFAULT_DIFF_PREFERENCES };
  for (const key of Object.keys(DIFF_CHOICES) as DiffChoiceKey[]) {
    const value = source[key];
    if (DIFF_CHOICES[key].some((c) => c.value === value)) {
      (resolved as Record<string, unknown>)[key] = value;
    }
  }
  for (const key of ["lineNumbers", "backgrounds"] as const) {
    if (typeof source[key] === "boolean") resolved[key] = source[key];
  }
  return resolved;
}

export interface InlineCodeColor {
  id: string;
  label: string;
  value: string;
}

export const INLINE_CODE_FOREGROUNDS: readonly InlineCodeColor[] = [
  { id: "fg", label: "Foreground", value: "var(--color-fg)" },
  { id: "fg-soft", label: "Soft foreground", value: "var(--color-fg-soft)" },
  { id: "info", label: "Info", value: "var(--color-info)" },
  { id: "ok", label: "Green", value: "var(--color-ok)" },
  { id: "warn", label: "Amber", value: "var(--color-warn)" },
  { id: "err", label: "Red", value: "var(--color-err)" },
  { id: "violet", label: "Violet", value: "var(--color-step-llm)" },
  { id: "teal", label: "Teal", value: "var(--color-step-structured)" },
  { id: "lime", label: "Lime", value: "var(--color-lime)" },
  ...ACCENTS.map((a) => ({
    id: `accent-${a.value}`,
    label: `${a.label} accent`,
    value: `var(--accent-${a.value})`,
  })),
];

export const INLINE_CODE_BACKGROUNDS: readonly InlineCodeColor[] = [
  { id: "none", label: "None", value: "transparent" },
  { id: "bg-1", label: "Raised surface", value: "var(--color-bg-1)" },
  { id: "bg-2", label: "Sunken surface", value: "var(--color-bg-2)" },
  { id: "bg-3", label: "Strong surface", value: "var(--color-bg-3)" },
  { id: "accent-wash", label: "Accent wash", value: "var(--color-accent-wash)" },
  { id: "info-wash", label: "Info wash", value: "var(--color-info-wash)" },
];

export const INLINE_CODE_FG_PROPERTY = "--inline-code-fg";
export const INLINE_CODE_BG_PROPERTY = "--inline-code-bg";

export const inlineCodeColorValue = (
  options: readonly InlineCodeColor[],
  id: string | null | undefined
): string | null => options.find((o) => o.id === id)?.value ?? null;

export type CodeHighlighter = "highlights" | "shiki-js";

const SIMD_PROBE = new Uint8Array([
  0, 97, 115, 109, 1, 0, 0, 0, 1, 5, 1, 96, 0, 1, 123, 3, 2, 1, 0, 10, 10, 1, 8, 0, 65, 0, 253, 15,
  253, 98, 11,
]);

export function supportsHighlights(): boolean {
  try {
    return (
      typeof WebAssembly === "object" &&
      typeof WebAssembly.validate === "function" &&
      WebAssembly.validate(SIMD_PROBE)
    );
  } catch {
    return false;
  }
}

export const CODE_HIGHLIGHTER: CodeHighlighter = supportsHighlights() ? "highlights" : "shiki-js";
