import { required } from "../../test/required";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useCallback, useMemo, useRef, useState, type ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import type { ChatAttention } from "../../utils/chatAttention";
import { OWNS_ESCAPE_ATTRIBUTE } from "../../hooks/useGlassPanel";
import { ChatHeader } from "./ChatHeader";
import { ChatSideColumn } from "./ChatSideColumn";
import { DISCUSSION_LIST_KEYS, SIDE_COLUMN_SHORTCUTS, keyHintText, shortcutText } from "./chatShortcuts";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { SideDiscussions } from "./SideDiscussions";
import type { SideColumnControls } from "./ChatPaneList";
import { useChatSideColumn } from "./useChatSideColumn";
import { useSideColumnView } from "../../stores/uiSelectors";
import { EMPTY_DISCUSSION_DRAFT, captureCodeSelection, type DiscussedCode, type SelectionThread, type ThreadStatus } from "./selectionDiscussions";
import { SelectionDiscussionContext, type DiscussionValue } from "./selectionDiscussionState";
import { parsePatch } from "../thread/toolChange/diffLineMapper";

vi.mock("./DiscussedCodeView", () => ({
  default: ({ code }: { code: DiscussedCode }) => <pre data-testid="discussed-code">{JSON.stringify(code)}</pre>,
}));

const file = required(parsePatch("diff --git a/src/a.ts b/src/a.ts\n--- a/src/a.ts\n+++ b/src/a.ts\n@@ -1,3 +1,3 @@\n-old\n+first\n+second\n+third\n")[0]);
const home = { kind: "worktree", wholeBranch: true } as const;
const thread = (id: string, line: number, status: ThreadStatus): SelectionThread => {
  const anchor = required(captureCodeSelection(file, { start: line, end: line, side: "additions" }, home));
  return {
    id, anchor, status, outdatedNoted: false, sessionId: null, links: [],
    git: { original: { ...anchor, code: `original ${id}` }, capture: { originalBlobId: "blob", originalCommitId: "commit" } },
  };
};
const THREE = [thread("inline", 1, { kind: "inline" }), thread("outdated", 2, { kind: "outdated" }), thread("gone", 3, { kind: "unavailable", lastKnown: "open" })];
const rows = () => screen.getAllByRole("button", { name: /^Discussion on / });

function Discussions({ threads, anchorError = null, reopen: onReopen = () => {}, children }: { threads: SelectionThread[]; anchorError?: string | null; reopen?: DiscussionValue["reopen"]; children: ReactNode }) {
  const [activeId, setActiveId] = useState<string | null>(null);
  const [focusRequest, setFocusRequest] = useState<string | null>(null);
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(new Set());
  const reopen = useCallback<DiscussionValue["reopen"]>((id, opts) => { onReopen(id, opts); setActiveId(id); setFocusRequest(opts?.focus ? id : null); }, [onReopen]);
  const value = useMemo<DiscussionValue>(() => ({
    selection: null, threads, activeId, collapsed, focusRequest, anchorError, canAsk: true,
    select: vi.fn(), discuss: vi.fn(async () => true), discussEntity: vi.fn(async () => {}),
    attach: vi.fn(), reopen, send: vi.fn(), cancel: vi.fn(), deleteDiscussion: vi.fn(async () => {}),
    reconcile: vi.fn(), reveal: null, discussGithub: vi.fn(async () => ({ opened: true as const, id: "d-1" })),
    attachThread: vi.fn(), canAttachGithub: false, attachGithub: vi.fn(), revealed: vi.fn(),
    draft: () => EMPTY_DISCUSSION_DRAFT, setDraft: vi.fn(), linkedTo: () => [], revealGithub: vi.fn(),
    link: vi.fn(async () => {}), unlink: vi.fn(), focusTaken: () => { setFocusRequest(null); },
    toggleCollapsed: (id) => { setCollapsed((c) => { const n = new Set(c); if (!n.delete(id)) n.add(id); return n; }); },
  }), [threads, activeId, collapsed, focusRequest, anchorError, reopen]);
  return <SelectionDiscussionContext.Provider value={value}>{children}</SelectionDiscussionContext.Provider>;
}

const header = (sideSection?: "changes") => (
  <ChatHeader label="Chat" attention={{ state: "idle", reason: null, since: null } as ChatAttention} isClosing={false} canStopGeneration={false} onClearMessages={vi.fn()} onStopGeneration={vi.fn()} onToggleSection={vi.fn()} {...(sideSection ? { sideSection } : {})} changesAvailable />
);

function Column({ register }: { register(controls: SideColumnControls | null): void }) {
  const panel = useRef<HTMLElement>(null);
  const side = useChatSideColumn({
    sessionId: "chat", view: useSideColumnView("chat"), worktreePath: null, isMainCheckout: false,
    counts: { changes: 0, discussions: 3, background: 0 }, register, panel, active: true,
    evidenceShown: false, onDirty: vi.fn(), onClose: vi.fn(), onSelect: vi.fn(),
  });
  return (
    <aside ref={panel}>
      {side.shownSection && (
        <ChatSideColumn section={side.shownSection} counts={{ changes: null, background: null }} available={side.available} onSection={side.select}>
          {side.shownSection === "discussions" ? <SideDiscussions /> : <section tabIndex={-1} aria-label="Background" data-chat-area="background" />}
        </ChatSideColumn>
      )}
    </aside>
  );
}

describe("SideDiscussions", () => {
  it("shows empty state with c hint at zero discussions and hides header toggle", () => {
    render(<Discussions threads={[]}>{header()}<SideDiscussions /></Discussions>);
    expect(screen.getByText("No discussions yet.")).toBeInTheDocument();
    expect(required(document.querySelector(".side-empty-hint")).querySelector("kbd.chat-comment-kbd")).toHaveTextContent("c");
    expect(screen.queryByLabelText("Discussions keys")).toBeNull();
    expect(screen.queryByTestId("local-chat-view-discussions")).toBeNull();
  });

  it("lists detached threads first with original code, then inline, and shows header alert on anchorError", () => {
    const { rerender } = render(
      <Discussions threads={THREE}>
        {header("changes")}
        <ChatSideColumn section="discussions" counts={{ changes: 4, background: null }} available={() => true} onSection={vi.fn()}>
          <SideDiscussions />
        </ChatSideColumn>
      </Discussions>
    );
    expect(screen.getByTestId("local-chat-view-discussions")).toBeVisible();
    expect(screen.getByLabelText("Discussions keys")).toBeInTheDocument();
    const detached = screen.getByRole("group", { name: "Detached, 2" });
    const inline = screen.getByRole("group", { name: "In Changes, 1" });
    expect(detached.compareDocumentPosition(inline) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(within(detached).getAllByLabelText("Original selected code").map((c) => c.textContent)).toEqual(["original outdated", "original gone"]);
    expect(within(inline).queryByLabelText("Original selected code")).toBeNull();

    rerender(<Discussions threads={[]} anchorError="git failed">{header()}<SideDiscussions /></Discussions>);
    const section = screen.getByRole("region", { name: "Discussions" });
    expect(section.firstElementChild).toBe(within(section).getByRole("alert"));
    const toggle = screen.getByTestId("local-chat-view-discussions");
    expect(toggle).toHaveAttribute("data-alert");
    expect(toggle).toHaveAccessibleName("Discussions, anchor error");
    expect(toggle.title).toContain(shortcutText(SIDE_COLUMN_SHORTCUTS.toggle));
  });

  it("navigates side column tabs, list rows, and opens/closes threads in place with diff chunk for inline only", async () => {
    let controls: SideColumnControls | null = null;
    const reopen = vi.fn();
    render(<Discussions threads={THREE} reopen={reopen}><Column register={(c) => (controls = c)} /></Discussions>);

    act(() => void required(controls).toggleSection("discussions"));
    await waitFor(() => expect(rows()[0]).toHaveFocus());
    fireEvent.keyDown(required(rows()[0]), { key: "ArrowDown" }); expect(rows()[1]).toHaveFocus();
    fireEvent.keyDown(required(rows()[1]), { key: "ArrowDown" }); expect(rows()[2]).toHaveFocus();
    fireEvent.keyDown(required(rows()[2]), { key: "ArrowUp" }); expect(rows()[1]).toHaveFocus();

    const tab = screen.getByRole("tab", { name: /Discussions/ });
    act(() => { tab.focus(); }); fireEvent.keyDown(tab, { key: "ArrowRight" });
    expect(screen.getByRole("tab", { name: /Background/ })).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(screen.getByRole("tablist"), { key: "ArrowDown" });
    expect(screen.getByRole("region", { name: "Background" })).toHaveFocus();

    fireEvent.click(screen.getByRole("tab", { name: /Discussions/ }));
    await waitFor(() => expect(rows()[0]).toHaveFocus());
    fireEvent.keyDown(required(rows()[0]), { key: "Enter" });
    expect(reopen).toHaveBeenLastCalledWith("outdated", { focus: true, inPlace: true });
    const card = await screen.findByTestId("selection-mini-thread");
    const composer = within(card).getByRole("textbox");
    await waitFor(() => expect(composer).toHaveFocus());
    expect(card).toHaveAttribute(OWNS_ESCAPE_ATTRIBUTE);
    expect(within(card).queryByLabelText("Code under discussion")).toBeNull();
    fireEvent.keyDown(composer, { key: "Escape" });
    await waitFor(() => expect(rows()[0]).toHaveFocus());

    fireEvent.click(required(rows()[2]));
    const inlineCard = await screen.findByTestId("selection-mini-thread");
    const code = JSON.parse((await within(inlineCard).findByTestId("discussed-code")).textContent ?? "") as DiscussedCode;
    expect(code.kind === "diff" && code.selection).toEqual({ start: 1, end: 1, side: "additions" });
  });

  it("groups Changes/transcript/open-file threads, restricts o to Changes, and exposes palette/copy/fold keys", () => {
    const reopen = vi.fn();
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    const inChanges = thread("inline", 1, { kind: "inline" });
    const onTool: SelectionThread = { ...thread("tool", 2, { kind: "inline" }), anchor: { ...inChanges.anchor, home: { kind: "tool_call", toolUseId: "tu-1" } } };
    const fullFile: SelectionThread = { ...thread("file", 3, { kind: "inline" }), anchor: { ...inChanges.anchor, fullFile: { checkout: "/w", turn: null } } };
    const outdated = thread("outdated", 2, { kind: "outdated" });

    render(<Discussions threads={[fullFile, onTool, inChanges, outdated]} reopen={reopen}><SideDiscussions /></Discussions>);
    expect(screen.getAllByRole("group").map((g) => g.getAttribute("aria-label"))).toEqual([
      "Detached, 1", "In Changes, 1", "In the transcript, 1", "In open files, 1",
    ]);
    const [outRow, changesRow, toolRow, fileRow] = rows();
    act(() => { required(changesRow).focus(); });
    const opened = focusedPaletteScopes();
    expect(opened.initial).toBe("discussions");
    expect(required(opened.contexts[0]).items.map((i) => [i.label, i.access])).toContainEqual([DISCUSSION_LIST_KEYS.showCode.label, { key: "o" }]);
    expect(required(opened.contexts[0]).items.map((i) => [i.label, i.access])).toContainEqual(["Fold earlier turns", { key: keyHintText(DISCUSSION_LIST_KEYS.fold) }]);

    for (const r of [outRow, toolRow, fileRow]) fireEvent.keyDown(required(r), { key: "o" });
    expect(reopen).not.toHaveBeenCalled();
    fireEvent.keyDown(required(changesRow), { key: "o" });
    expect(reopen).toHaveBeenCalledExactlyOnceWith("inline", { focus: true });

    act(() => { required(outRow).focus(); });
    expect(required(focusedPaletteScopes().contexts[0]).items.map((i) => i.label)).not.toContain(DISCUSSION_LIST_KEYS.showCode.label);
    fireEvent.keyDown(required(outRow), { key: "c", code: "KeyC", metaKey: true });
    expect(writeText).toHaveBeenCalledExactlyOnceWith("original outdated");
    expect(fireEvent.keyDown(required(outRow), { key: "ArrowLeft" })).toBe(false);
    expect(fireEvent.keyDown(required(outRow), { key: "ArrowLeft" })).toBe(true);
    expect(fireEvent.keyDown(required(outRow), { key: "ArrowRight" })).toBe(false);
  });
});
