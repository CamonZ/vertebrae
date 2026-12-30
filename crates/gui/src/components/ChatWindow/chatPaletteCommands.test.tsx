import { required } from "../../test/required";
import { act, render, screen } from "@testing-library/react";
import { useRef } from "react";
import { describe, expect, it, vi } from "vitest";
import type { PaletteItem } from "../CommandPalette/paletteModel";
import { contextScope, focusedPaletteScopes, usePaletteScope } from "../CommandPalette/paletteScopes";
import { CHAT_SHORTCUT_SECTIONS } from "./ChatShortcutHints";
import { WorkspaceCommandsContext, chatPaneItems, useChatPaletteScope, workspaceChatItems, type ChatPaneCommands, type WorkspaceCommands } from "./chatPaletteCommands";
import { BACKGROUND_LIST_KEYS, CHANGES_VIEWED_KEY, DISCUSSION_LIST_KEYS, REVIEW_SWITCH_VIEW, SIDE_COLUMN_SHORTCUTS, WORKSPACE_SHORTCUTS, keyHintText, shortcutText } from "./chatShortcuts";

const workspace = (): WorkspaceCommands => ({
  toggleExpanded: vi.fn(), focusPaneByOffset: vi.fn(), focusNeedingYou: vi.fn(), moveActivePane: vi.fn(),
  openFreshChat: vi.fn(), closeActivePane: vi.fn(), openPaneFind: vi.fn(), toggleHistoryVisibility: vi.fn(),
  toggleSideColumn: vi.fn(), toggleSideSection: vi.fn(), openShortcutSheet: vi.fn(),
});

const pane = (overrides: Partial<ChatPaneCommands> = {}): ChatPaneCommands => ({
  stop: vi.fn(), permissionModes: [{ value: "default", label: "Ask" }, { value: "acceptEdits", label: "Accept edits" }],
  permissionMode: "default", setPermissionMode: vi.fn(), openModelSettings: vi.fn(),
  review: { branch: "vertebrae-b9888dab", open: vi.fn(), opening: false, error: null },
  linkedTicket: { id: "b9888dab-0000", title: "Palette scopes" }, openTicket: vi.fn(), startFresh: vi.fn(), clearMessages: vi.fn(), ...overrides,
});

const sectionItem: PaletteItem = { id: "discussions-reply", scope: "discussions", label: "Open and reply", access: { key: "↵" }, run: () => undefined };

function Pane({ items }: { items: () => readonly PaletteItem[] }) {
  const paneRef = useRef<HTMLDivElement>(null), secRef = useRef<HTMLElement>(null);
  useChatPaletteScope(paneRef, items);
  usePaletteScope(secRef, () => [contextScope("discussions", [sectionItem])]);
  return (
    <div ref={paneRef}>
      <textarea aria-label="Composer" />
      <section ref={secRef} data-chat-area="discussions" aria-label="Discussions"><button type="button">Thread row</button></section>
    </div>
  );
}

function renderPane(commands = workspace(), items = () => chatPaneItems(pane())) {
  const view = render(<WorkspaceCommandsContext.Provider value={() => commands}><Pane items={items} /></WorkspaceCommandsContext.Provider>);
  return { commands, view };
}

describe("chatPaletteCommands", () => {
  it("resolves This chat, focused section, and All scopes with gated items", () => {
    const { commands, view } = renderPane();
    expect(focusedPaletteScopes(document.body)).toEqual({ contexts: [], initial: "all" });

    act(() => { screen.getByLabelText("Composer").focus(); });
    const chat = focusedPaletteScopes();
    expect(chat.initial).toBe("chat");
    expect(chat.contexts.map((s) => s.label)).toEqual(["This chat"]);
    const items = required(chat.contexts[0]).items;
    expect(items.slice(0, 2).map((i) => [i.label, i.access])).toEqual([
      [SIDE_COLUMN_SHORTCUTS.toggle.label, { key: shortcutText(SIDE_COLUMN_SHORTCUTS.toggle) }],
      [SIDE_COLUMN_SHORTCUTS.files.label, { key: shortcutText(SIDE_COLUMN_SHORTCUTS.files) }],
    ]);
    expect(items.map((i) => i.label)).toEqual(expect.arrayContaining(["Stop generation", "Permission mode: Accept edits", "Change model…", "Open linked ticket", "Clear messages"]));
    expect(items.map((i) => i.label)).not.toContain("Permission mode: Ask");
    for (const label of ["Change model…", "Open review", "Open linked ticket", "Clear messages"]) expect(required(items.find((i) => i.label === label)).access).toBe("palette-only");
    void required(items.find((i) => i.label === WORKSPACE_SHORTCUTS.nextChatTab.label)).run();
    expect(commands.focusPaneByOffset).toHaveBeenCalledWith(1);
    void required(items.find((i) => i.label === SIDE_COLUMN_SHORTCUTS.background.label)).run();
    expect(commands.toggleSideSection).toHaveBeenCalledWith("background");

    act(() => { screen.getByRole("button", { name: "Thread row" }).focus(); });
    const sec = focusedPaletteScopes();
    expect(sec.initial).toBe("discussions");
    expect(sec.contexts.map((s) => s.label)).toEqual(["Discussions", "This chat"]);
    expect(required(sec.contexts[0]).items.map((i) => i.label)).toEqual([
      "Open and reply", SIDE_COLUMN_SHORTCUTS.toggle.label, SIDE_COLUMN_SHORTCUTS.files.label, SIDE_COLUMN_SHORTCUTS.discussions.label, SIDE_COLUMN_SHORTCUTS.background.label,
    ]);
    view.unmount();

    renderPane(workspace(), () => chatPaneItems(pane({ stop: null, linkedTicket: null, review: null })));
    act(() => { screen.getByLabelText("Composer").focus(); });
    const gated = required(focusedPaletteScopes().contexts[0]).items.map((i) => i.label);
    expect(gated).not.toContain("Stop generation");
    expect(gated).not.toContain("Open linked ticket");
    expect(gated).not.toContain("Open review");
  });

  it("opens the branch's review, and offers nothing that opens Changes", () => {
    const commands = pane();
    const items = [...workspaceChatItems(workspace()), ...chatPaneItems(commands)];
    const review = items.find((i) => i.label === "Open review");
    expect(review?.hint).toBe("vertebrae-b9888dab");
    void review?.run();
    expect(commands.review?.open).toHaveBeenCalledOnce();
    expect(items.filter((i) => /changes/i.test(i.label))).toEqual([]);
    expect(CHAT_SHORTCUT_SECTIONS.flatMap(({ title, shortcuts }) => [title, ...shortcuts.map(({ label }) => label)]).filter((text) => /\bChanges\b/.test(text))).toEqual([REVIEW_SWITCH_VIEW.label]);
  });

  it("matches all palette keys against the shortcut sheet and gates moveChat", () => {
    const sheetKeys = new Set(CHAT_SHORTCUT_SECTIONS.flatMap((s) => s.shortcuts.map((k) => k.keys.join(""))));
    const keys = [...workspaceChatItems(workspace()), ...chatPaneItems(pane())].flatMap((i) => (i.access && i.access !== "palette-only" ? [i.access.key] : []));
    expect(keys.length).toBeGreaterThan(10);
    for (const k of keys) expect(sheetKeys, k).toContain(k);
    for (const h of [...Object.values(DISCUSSION_LIST_KEYS), ...Object.values(BACKGROUND_LIST_KEYS), { keys: [CHANGES_VIEWED_KEY] }]) {
      expect(sheetKeys, keyHintText(h)).toContain(keyHintText(h));
    }

    const moveChat: PaletteItem = { id: "chat-move", scope: "chat", label: "Move to project", run: vi.fn() };
    const action = chatPaneItems(pane({ moveChat })).find((i) => i.label === "Move to project");
    expect(action?.access).toBeUndefined();
    void action?.run();
    expect(moveChat.run).toHaveBeenCalledOnce();
    expect(chatPaneItems(pane()).map((i) => i.label)).not.toContain("Move to project");
  });
});
