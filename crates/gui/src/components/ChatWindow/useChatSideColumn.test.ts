import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useSideColumnView } from "../../stores/uiSelectors";
import type { SideCounts } from "../../stores/panels";
import type { SideColumnControls } from "./ChatPaneList";
import { useChatSideColumn } from "./useChatSideColumn";

const loadWorktreeChanges = vi.hoisted(() => vi.fn());
vi.mock("../../bindings", () => ({ commands: { loadWorktreeChanges } }));
const dirtyPaths = vi.hoisted(() => vi.fn<(worktree: string) => string[]>(() => []));
vi.mock("./workspace/documentStore", () => ({ dirtyPaths }));

const SESSION = "chat";
const NONE: SideCounts = { changes: 0, discussions: 0, background: 0 };
const view = () => useUIStore.getState().chatViews.bySession[SESSION];
const presentation = () => useUIStore.getState().chrome.chatPanelPresentation;

function setup({ worktreePath = "/w" as string | null, counts = NONE, onDirty = vi.fn() } = {}) {
  let controls: SideColumnControls | null = null;
  const hook = renderHook(() => useChatSideColumn({
    sessionId: SESSION, view: useSideColumnView(SESSION), worktreePath, isMainCheckout: false,
    counts, panel: { current: null }, register: (next) => { controls = next; },
    active: true, evidenceShown: false, onDirty, onClose: vi.fn(), onSelect: vi.fn(),
  }));
  return { hook, controls: () => required(controls) };
}

afterEach(() => { useUIStore.getState().forget(); useUIStore.getState().setChatPanelPresentation("compact"); });

describe("useChatSideColumn", () => {
  it.each([
    { checkout: "/w", counts: { changes: null, discussions: 2, background: 0 }, opens: "changes" },
    { checkout: "/w", counts: { changes: 0, discussions: 2, background: 1 }, opens: "changes" },
    { checkout: null, counts: { changes: null, discussions: 2, background: 1 }, opens: "discussions" },
    { checkout: null, counts: { changes: null, discussions: 0, background: 1 }, opens: "background" },
  ] as const)("toggle opens $opens then closes (checkout=$checkout)", ({ checkout, counts, opens }) => {
    const { controls } = setup({ worktreePath: checkout, counts });
    act(() => void controls().toggle()); expect(view()).toMatchObject({ open: true, section: opens });
    act(() => void controls().toggle()); expect(view()).toMatchObject({ open: false, section: opens });
  });

  it("toggles sections, refuses Changes without checkout, and drops stale unmount loads", async () => {
    const { controls, hook } = setup({ worktreePath: null });
    let taken = true;
    act(() => void (taken = controls().toggleSection("changes")));
    expect(taken).toBe(false); expect(view()).toBeUndefined();
    act(() => void controls().toggleSection("background")); expect(view()).toMatchObject({ open: true, section: "background" });
    act(() => void controls().toggleSection("discussions")); expect(view()).toMatchObject({ open: true, section: "discussions" });
    act(() => void controls().toggleSection("discussions")); expect(view()).toMatchObject({ open: false, section: "discussions" });
    hook.unmount();

    useUIStore.getState().forget();
    let resolve!: (v: unknown) => void;
    loadWorktreeChanges.mockReturnValueOnce(new Promise((done) => { resolve = done; }));
    const s2 = setup();
    const { toggle } = s2.controls();
    act(() => void toggle());
    s2.hook.unmount();
    await act(async () => { resolve({ status: "ok", data: { files: [{ path: "a" }] } }); });
    expect(loadWorktreeChanges).toHaveBeenCalledOnce();
    expect(view()?.open ?? false).toBe(false);
  });

  it("manages compact/expanded presentation, leaveExpanded, and unsaved document guards", () => {
    const onDirty = vi.fn();
    const { controls } = setup({ onDirty });
    act(() => void controls().toggleSection("changes"));
    expect(presentation()).toBe("expanded");
    expect(useUIStore.getState().chrome.sideColumnExpandedFor).toBe(SESSION);
    act(() => void controls().toggleSection("discussions"));
    expect(presentation()).toBe("expanded");
    act(() => { useUIStore.getState().setChatPanelPresentation("compact"); });
    expect(view()).toMatchObject({ open: false });

    act(() => void controls().toggleSection("changes"));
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
    act(() => void controls().toggleSection("changes"));
    expect(useUIStore.getState().chrome.sideColumnExpandedFor).toBeNull();
    act(() => void (left = controls().leaveExpanded()));
    expect(left).toBe(false);
    act(() => void controls().toggleSection("changes"));
    expect(presentation()).toBe("expanded");
  });
});
