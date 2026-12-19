import { required } from "../../test/required";
import { describe, expect, it } from "vitest";
import { CHANGES_HINT_GROUPS, CHAT_HELP_SHORTCUT, DISCUSSION_ASK_SHORTCUT, DISCUSSION_COLLAPSE_SHORTCUT, DISCUSSION_SEND_SHORTCUT, matchesChatShortcut, presentChatShortcut, shortcutText } from "./chatShortcuts";

describe("chatShortcuts", () => {
  it("presents Apple/non-Apple shortcuts, matches keys, and exposes Changes hint groups", () => {
    expect(presentChatShortcut(CHAT_HELP_SHORTCUT, "MacIntel")).toEqual({ keys: ["⌘", "⇧", "/"], ariaLabel: "Command Shift slash" });
    expect(presentChatShortcut(CHAT_HELP_SHORTCUT, "Linux x86_64")).toEqual({ keys: ["Meta", "Shift", "/"], ariaLabel: "Meta Shift slash" });
    expect(presentChatShortcut(null, "MacIntel")).toBeNull();
    for (const key of CHAT_HELP_SHORTCUT.keys) expect(matchesChatShortcut({ key, metaKey: true, shiftKey: true }, CHAT_HELP_SHORTCUT)).toBe(true);
    expect(matchesChatShortcut({ key: "/", metaKey: false, shiftKey: true }, CHAT_HELP_SHORTCUT)).toBe(false);

    const pairs = (title: string) => required(CHANGES_HINT_GROUPS.find((g) => g.title === title)).hints.map((h) => [h.keys.join(""), h.label]);
    const collapse = shortcutText(DISCUSSION_COLLAPSE_SHORTCUT);
    expect(pairs("Changes · line cursor")).toEqual(expect.arrayContaining([["o", "Open discussion or GitHub thread at line"], [collapse, "Collapse or expand the discussion at line"]]));
    expect(pairs("Changes · inline discussion")).toEqual([
      ["↵", "Open discussion (on its marker)"], [shortcutText(DISCUSSION_ASK_SHORTCUT), "Ask follow-up"],
      [shortcutText(DISCUSSION_SEND_SHORTCUT), "Send to main chat"], [collapse, "Collapse or expand earlier turns"],
      ["↵", "Show all turns (on “▸ N earlier turns”)"], ["Esc", "Close and return to line"],
    ]);
    expect(pairs("Changes · unchanged lines")).toEqual(expect.arrayContaining([["↵", "Expand toward where you came from"], ["⌥↵", "Expand the other way"]]));
  });
});
