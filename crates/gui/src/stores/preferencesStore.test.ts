import { describe, expect, it, vi } from "vitest";
import { usePreferencesStore as prefs, migrateUIPreferences } from "./preferencesStore";
import { useUIStore } from "./uiStore";
import { required } from "../test/required";

const key = "vertebrae-ui-storage";
async function restore(state: unknown, version = 1) {
  localStorage.setItem(key, JSON.stringify({ state, version }));
  await prefs.persist.rehydrate();
  return prefs.getState();
}
it("never writes drafts or panel changes to preference storage", () => {
  const write = vi.spyOn(Storage.prototype, "setItem");
  try {
    useUIStore.getState().setDraft("chat", "unsent");
    useUIStore.getState().openPanel("chat");
    expect(write).not.toHaveBeenCalled();
  } finally {
    write.mockRestore();
  }
});
it("round-trips only preferences, including discussion and code settings", async () => {
  const actions = prefs.getState();
  expect(actions).toMatchObject({
    theme: "system",
    thinkingIndicatorStyle: "shimmer",
    textSize: "default",
    externalEditor: "",
  });
  const choice = { mode: "dedicated" as const, providerId: "custom", modelId: "dedicated" };
  actions.setInlineDiscussionPreference(choice);
  actions.setTheme("dark");
  actions.setTypePairing("technical");
  actions.setTextSize(112);
  actions.setThinkingIndicatorStyle("uplink");
  actions.setExternalEditor("app:/Editor.app");
  actions.setCodeTheme("dark", "tokyo-night");
  actions.setCodeTheme("light", "github-light");
  actions.setDiffPreferences({ diffStyle: "split" });
  actions.setInlineCodeForeground("info");
  actions.setInlineCodeBackground("bg-2");
  const saved = JSON.parse(required(localStorage.getItem(key))) as { state: unknown };
  expect(saved.state).toEqual(JSON.parse(JSON.stringify(prefs.getState())));
  prefs.setState(prefs.getInitialState(), true);
  expect(await restore(saved.state)).toMatchObject({
    inlineDiscussionPreference: choice,
    theme: "dark",
    typePairing: "technical",
    textSize: 112,
    thinkingIndicatorStyle: "uplink",
    externalEditor: "app:/Editor.app",
    codeThemeDark: "tokyo-night",
    codeThemeLight: "github-light",
    diffPreferences: { diffStyle: "split" },
    inlineCodeForeground: "info",
    inlineCodeBackground: "bg-2",
  });
});
it("sanitizes legacy fonts, density, and malformed preferences", async () => {
  const migrated = await restore(
    { readingTextSize: 112, density: "compact", customTypefaces: { prose: " Georgia ", mono: 42 } },
    0
  );
  expect(migrated).toMatchObject({
    textSize: 112,
    useCustomTypeface: true,
    inlineDiscussionPreference: { mode: "follow" },
  });
  expect(migrated.customTypefaces).toEqual({ prose: "Georgia" });
  expect(migrated).not.toHaveProperty("density");
  expect(
    await restore({
      thinkingIndicatorStyle: "classic",
      textSize: "huge",
      inlineDiscussionPreference: { mode: "dedicated" },
    })
  ).toMatchObject({
    textSize: "default",
    thinkingIndicatorStyle: "shimmer",
    inlineDiscussionPreference: { mode: "invalid" },
  });
  migrated.setTextSize(400);
  expect(prefs.getState().textSize).toBe("default");
});
describe("migrateUIPreferences", () => {
  it.each([
    [{ readingTextSize: "larger", density: "compact" }, "larger"],
    [{ readingTextSize: "small", density: "auto" }, 95],
    [{ readingTextSize: 140 }, 140],
    [{ readingTextSize: "default", density: "comfortable" }, "medium"],
    [{ readingTextSize: "default", density: "compact" }, "small"],
    [{ density: "default" }, "default"],
    [{ density: "auto" }, "default"],
    [{ readingTextSize: "constructor", density: 7 }, "default"],
    [{}, "default"],
  ])("maps %j to text size %j", (legacy, textSize) => {
    expect(migrateUIPreferences({ theme: "dark", ...legacy }, 0)).toEqual({
      theme: "dark",
      textSize,
    });
  });

  it("leaves current and unreadable state alone", () => {
    const current = { textSize: "large", density: "compact" };
    expect(migrateUIPreferences(current, 1)).toBe(current);
    expect(migrateUIPreferences(null, 0)).toBeNull();
  });
});
