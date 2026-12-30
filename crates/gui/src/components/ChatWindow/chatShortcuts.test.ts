import { required } from "../../test/required";
import { describe, expect, it } from "vitest";
import * as shortcuts from "./chatShortcuts";
import { CHAT_HELP_SHORTCUT, DISCUSSION_ASK_SHORTCUT, DISCUSSION_COLLAPSE_SHORTCUT, DISCUSSION_SEND_SHORTCUT, matchesChatShortcut, presentChatShortcut, REVIEW_HINT_GROUPS, shortcutText, startFreshShortcut, type ChatShortcutDefinition } from "./chatShortcuts";

describe("chatShortcuts", () => {
  it("presents Apple/non-Apple shortcuts, matches keys, and exposes review hint groups", () => {
    expect(presentChatShortcut(CHAT_HELP_SHORTCUT, "MacIntel")).toEqual({ keys: ["⌘", "⇧", "/"], ariaLabel: "Command Shift slash" });
    expect(presentChatShortcut(CHAT_HELP_SHORTCUT, "Linux x86_64")).toEqual({ keys: ["Meta", "Shift", "/"], ariaLabel: "Meta Shift slash" });
    expect(presentChatShortcut(null, "MacIntel")).toBeNull();
    for (const key of CHAT_HELP_SHORTCUT.keys) expect(matchesChatShortcut({ key, metaKey: true, shiftKey: true }, CHAT_HELP_SHORTCUT)).toBe(true);
    expect(matchesChatShortcut({ key: "/", metaKey: false, shiftKey: true }, CHAT_HELP_SHORTCUT)).toBe(false);

    const pairs = (title: string) => required(REVIEW_HINT_GROUPS.find((g) => g.title === title)).hints.map((h) => [h.keys.join(""), h.label]);
    const collapse = shortcutText(DISCUSSION_COLLAPSE_SHORTCUT);
    expect(pairs("Review · line cursor")).toEqual(expect.arrayContaining([["o", "Open discussion or GitHub thread at line"], [collapse, "Collapse or expand the discussion at line"]]));
    expect(pairs("Code · inline discussion")).toEqual([
      ["↵", "Open discussion (on its marker)"], [shortcutText(DISCUSSION_ASK_SHORTCUT), "Ask follow-up"],
      [shortcutText(DISCUSSION_SEND_SHORTCUT), "Send to main chat"], [collapse, "Collapse or expand earlier turns"],
      ["↵", "Show all turns (on “▸ N earlier turns”)"], ["Esc", "Close and return to line"],
    ]);
    expect(pairs("Review · unchanged lines")).toEqual(expect.arrayContaining([["↵", "Expand toward where you came from"], ["⌥↵", "Expand the other way"]]));
  });

  it.each([["MacIntel", ["⌘", "⇧", "N"]], ["Linux x86_64", ["Ctrl", "Shift", "N"]], ["Win32", ["Ctrl", "Shift", "N"]]])("starts fresh on %s with keys nothing else has", (platform, keys) => {
    const fresh = startFreshShortcut(platform);
    expect(presentChatShortcut(fresh, platform)?.keys).toEqual(keys);

    const isShortcut = (value: unknown): value is ChatShortcutDefinition => typeof value === "object" && value !== null && "modifiers" in value;
    const others = Object.values(shortcuts)
      .flatMap((value): unknown[] => (isShortcut(value) || typeof value !== "object" ? [value] : Object.values(value)))
      .filter(isShortcut)
      .filter((value) => value !== shortcuts.START_FRESH_SHORTCUT);
    expect(others.length).toBeGreaterThan(20);
    const held = (modifier: "ctrl" | "meta") => fresh.modifiers.includes(modifier);
    const event = { key: "N", code: "KeyN", shiftKey: true, altKey: false, ctrlKey: held("ctrl"), metaKey: held("meta") };
    expect(shortcuts.matchesExactChatShortcut(event, fresh)).toBe(true);
    expect(others.filter((other) => shortcuts.matchesExactChatShortcut(event, other))).toEqual([]);
  });
});
