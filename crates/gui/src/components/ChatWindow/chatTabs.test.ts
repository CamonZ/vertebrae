import { required } from "../../test/required";
import { describe, expect, it } from "vitest";
import { chatAttentionText } from "../../utils/chatAttention";
import { presentChatShortcut, WORKSPACE_SHORTCUTS } from "./chatShortcuts";
import { chatNumberHint, chatTabLabel, chatTabTooltip, inlineTabs, runAttention, type ChatTabModel } from "./chatTabs";

const tab = (id: string, overrides: Partial<ChatTabModel> = {}): ChatTabModel => ({
  id, title: `Chat ${id}`, attention: { state: "idle", reason: null, since: null }, isRun: false, project: null, ...overrides,
});

describe("chatTabs", () => {
  it("computes number hints, labels, tooltips, run attention, and inline overflow slots", () => {
    const prefix = required(presentChatShortcut(WORKSPACE_SHORTCUTS.chatByNumber)).keys.slice(0, -1).join("");
    expect([chatNumberHint(0, 3), chatNumberHint(7, 12), chatNumberHint(8, 12), chatNumberHint(11, 12)]).toEqual([`${prefix}1`, `${prefix}8`, null, `${prefix}9`]);

    const blocked = tab("a", { title: "Fix login", attention: { state: "blocked", reason: "gate", since: null } });
    const state = chatAttentionText(blocked.attention);
    expect(chatTabLabel(blocked)).toBe(`Fix login, ${state}`);
    expect(chatTabLabel(tab("r", { title: "Run", isRun: true }))).toMatch(/, run, read-only$/);
    expect(chatTabTooltip(blocked, "⌘⌥1")).toBe(`Fix login · ${state} · ⌘⌥1`);
    expect(chatTabTooltip(blocked, null)).toBe(`Fix login · ${state}`);

    expect([runAttention(undefined).state, runAttention("failed").state, runAttention("executing").state]).toEqual(["idle", "error", "running"]);
    expect(runAttention("completed")).toEqual({ state: "idle", reason: "completed", since: null });

    const tabs = ["a", "b", "c", "d", "e"].map((id) => tab(id));
    const shown = (activeId: string | null, cap: number) => inlineTabs(tabs, activeId, cap).map((t) => t.id);
    expect(shown("a", 5)).toEqual(["a", "b", "c", "d", "e"]);
    expect(shown("b", 3)).toEqual(["a", "b", "c"]);
    expect(shown("e", 3)).toEqual(["a", "b", "e"]);
    expect(shown("d", 0)).toEqual(["d"]);
  });
});
