import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ACCENTS } from "./accents";
import {
  CODE_THEMES,
  DEFAULT_DIFF_PREFERENCES,
  INLINE_CODE_FOREGROUNDS,
  codeThemePair,
  codeThemesFor,
  inlineCodeColorValue,
  resolveCodeTheme,
  resolveDiffPreferences,
  supportsHighlights,
} from "./codeAppearance";

describe("codeAppearance", () => {
  afterEach(() => { vi.unstubAllGlobals(); });

  it("lists every bundled theme once across dark and light appearances", () => {
    expect(CODE_THEMES).toHaveLength(75);
    expect(new Set(CODE_THEMES.map((t) => t.name)).size).toBe(75);
    expect(codeThemesFor("dark")).toHaveLength(49);
    expect(codeThemesFor("light")).toHaveLength(26);
    expect(codeThemesFor("light").every((t) => t.scheme === "light")).toBe(true);
  });

  it("resolves theme pairs with per-appearance fallbacks and stable identity", () => {
    expect(resolveCodeTheme("gone", "dark")).toBe("pierre-dark");
    expect(resolveCodeTheme(undefined, "light")).toBe("pierre-light");
    expect(codeThemePair("gone", "one-light")).toEqual({ dark: "pierre-dark", light: "one-light" });
    expect(codeThemePair("github-light", "nord")).toEqual({ dark: "pierre-dark", light: "pierre-light" });
    expect(codeThemePair("nord", "one-light")).toBe(codeThemePair("nord", "one-light"));
  });

  it("repairs stored diff preferences", () => {
    expect(resolveDiffPreferences(undefined)).toEqual(DEFAULT_DIFF_PREFERENCES);
    expect(
      resolveDiffPreferences({ diffStyle: "split", lineDiffType: "bogus", lineNumbers: "no", backgrounds: false, extra: 1 })
    ).toEqual({ ...DEFAULT_DIFF_PREFERENCES, diffStyle: "split", backgrounds: false });
  });

  it("resolves inline code colors and declares fixed accent tokens in tokens.css", () => {
    expect(inlineCodeColorValue(INLINE_CODE_FOREGROUNDS, null)).toBeNull();
    expect(inlineCodeColorValue(INLINE_CODE_FOREGROUNDS, "gone")).toBeNull();
    expect(inlineCodeColorValue(INLINE_CODE_FOREGROUNDS, "info")).toBe("var(--color-info)");
    const css = readFileSync(resolve(__dirname, "../styles/tokens.css"), "utf8");
    const fixed = css.slice(css.indexOf("Fixed accent colours"));
    for (const accent of ACCENTS) {
      expect(inlineCodeColorValue(INLINE_CODE_FOREGROUNDS, `accent-${accent.value}`)).toBe(`var(--accent-${accent.value})`);
      expect(fixed.match(new RegExp(`--accent-${accent.value}:`, "g"))).toHaveLength(4);
    }
  });

  it("detects WebAssembly SIMD and falls back to Shiki JS when unavailable", async () => {
    expect(supportsHighlights()).toBe(true);
    vi.stubGlobal("WebAssembly", { ...WebAssembly, validate: () => false });
    expect(supportsHighlights()).toBe(false);
    vi.stubGlobal("WebAssembly", undefined);
    expect(supportsHighlights()).toBe(false);

    vi.resetModules();
    vi.stubGlobal("WebAssembly", { validate: () => false });
    const { CODE_HIGHLIGHTER } = await import("./codeAppearance");
    expect(CODE_HIGHLIGHTER).toBe("shiki-js");
  });
});
