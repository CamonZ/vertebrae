import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useSideColumnView } from "../../stores/uiSelectors";
import type { SideCounts } from "../../stores/panels";
import type { SideColumnControls } from "./ChatPaneList";
import { useChatSideColumn } from "./useChatSideColumn";

const dirtyPaths = vi.hoisted(() => vi.fn<(worktree: string) => string[]>(() => []));
vi.mock("./workspace/documentStore", () => ({ dirtyPaths }));

const SESSION = "chat";
const NONE: SideCounts = { files: 0, discussions: 0, background: 0 };
const view = () => useUIStore.getState().chatViews.bySession[SESSION];
const presentation = () => useUIStore.getState().chrome.chatPanelPresentation;

function setup({ worktreePath = "/w" as string | null, counts = NONE, onDirty = vi.fn() } = {}) {
  let controls: SideColumnControls | null = null;
  renderHook(() => useChatSideColumn({
    sessionId: SESSION, view: useSideColumnView(SESSION), worktreePath,
    counts, panel: { current: null }, register: (next) => { controls = next; },
    active: true, evidenceShown: false, onDirty, onClose: vi.fn(), onSelect: vi.fn(),
  }));
  return { controls: () => required(controls) };
}

afterEach(() => { useUIStore.getState().forget(); useUIStore.getState().setChatPanelPresentation("compact"); });

describe("useChatSideColumn", () => {
  it.each([
    { checkout: "/w", counts: { files: null, discussions: 2, background: 0 }, opens: "files" },
    { checkout: "/w", counts: { files: 0, discussions: 2, background: 1 }, opens: "files" },
    { checkout: null, counts: { files: null, discussions: 2, background: 1 }, opens: "discussions" },
    { checkout: null, counts: { files: null, discussions: 0, background: 1 }, opens: "background" },
  ] as const)("toggle opens $opens then closes (checkout=$checkout)", ({ checkout, counts, opens }) => {
    const { controls } = setup({ worktreePath: checkout, counts });
    act(() => void controls().toggle()); expect(view()).toMatchObject({ open: true, section: opens });
    act(() => void controls().toggle()); expect(view()).toMatchObject({ open: false, section: opens });
  });

  it("toggles sections, and refuses Files without a checkout", () => {
    const { controls } = setup({ worktreePath: null });
    let taken = true;
    act(() => void (taken = controls().toggleSection("files")));
    expect(taken).toBe(false); expect(view()).toBeUndefined();
    act(() => void controls().toggleSection("background")); expect(view()).toMatchObject({ open: true, section: "background" });
    act(() => void controls().toggleSection("discussions")); expect(view()).toMatchObject({ open: true, section: "discussions" });
    act(() => void controls().toggleSection("discussions")); expect(view()).toMatchObject({ open: false, section: "discussions" });
  });

  it("manages compact/expanded presentation, leaveExpanded, and unsaved document guards", () => {
    const onDirty = vi.fn();
    const { controls } = setup({ onDirty });
    act(() => void controls().toggleSection("files"));
    expect(presentation()).toBe("expanded");
    expect(useUIStore.getState().chrome.sideColumnExpandedFor).toBe(SESSION);
    act(() => void controls().toggleSection("discussions"));
    expect(presentation()).toBe("expanded");
    act(() => { useUIStore.getState().setChatPanelPresentation("compact"); });
    expect(view()).toMatchObject({ open: false });

    act(() => void controls().toggleSection("files"));
    dirtyPaths.mockReturnValueOnce(["a.ts"]);
    act(() => void controls().leaveExpanded());
    expect(onDirty).toHaveBeenCalledWith(["a.ts"]);
    expect(presentation()).toBe("expanded");

    let left = false;
    act(() => void (left = controls().leaveExpanded()));
    expect(left).toBe(true); expect(presentation()).toBe("compact");
    act(() => void (left = controls().leaveExpanded()));
    expect(left).toBe(false);

    act(() => { useUIStore.getState().setChatPanelPresentation("expanded"); });
    act(() => void controls().toggleSection("files"));
    expect(useUIStore.getState().chrome.sideColumnExpandedFor).toBeNull();
    act(() => void (left = controls().leaveExpanded()));
    expect(left).toBe(false);
    act(() => void controls().toggleSection("files"));
    expect(presentation()).toBe("expanded");
  });
});
