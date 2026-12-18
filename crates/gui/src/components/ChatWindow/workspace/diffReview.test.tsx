import { required } from "../../../test/required";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { forwardRef, useImperativeHandle, useMemo, useState, type ReactNode, type Ref } from "react";
import { DIFFS_TAG_NAME } from "@pierre/diffs";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { selectInShadowTreeLikeWebKit } from "../../../test/composedRanges";
import type { WorktreeChange } from "../../../bindings";
import PatchFiles from "../../thread/toolChange/PatchFiles";
import AllChangesRenderer, { type AllChangesViewProps } from "./AllChangesView";
import { preparePatches } from "../../thread/toolChange/preparePatches";
import { DiffReviewContext, type DiffReviewValue } from "../../thread/toolChange/DiffReviewContext";
import { computePlacements, createDiffComment, parseWorktreeSnapshot } from "../../thread/toolChange/diffComments";
import { parsePatch, type ToolPatch } from "../../thread/toolChange/diffLineMapper";
import { filePatch, numbered } from "../../thread/toolChange/diffPatchBuilder.test.helpers";
import type { PendingComment } from "../assistantTextComments";
import { EMPTY_DISCUSSION_DRAFT } from "../selectionDiscussions";
import { SelectionDiscussionActionsContext, type DiscussionActions } from "../selectionDiscussionState";

interface DiffItem { id: string; fileDiff: { name: string }; annotations?: Array<{ side: string; lineNumber: number; metadata: unknown }>; version?: number; collapsed?: boolean }
interface MockProps {
  fileDiff: { name: string };
  options?: { enableGutterUtility?: boolean; enableLineSelection?: boolean; onGutterUtilityClick?: (range: unknown, ctx?: unknown) => void };
  items?: DiffItem[];
  lineAnnotations?: Array<{ side: string; lineNumber: number; metadata: unknown }>;
  selectedLines?: unknown;
  onSelectedLinesChange?: (s: unknown) => void;
  renderAnnotation?: (...args: unknown[]) => ReactNode;
}
const seen = vi.hoisted(() => ({ scrollTo: vi.fn(), fileDiffs: [] as MockProps[], codeView: null as MockProps | null, range: { start: 6, end: 6, side: "additions" } as Record<string, unknown> }));

vi.mock("@pierre/diffs/react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@pierre/diffs/react")>()),
  FileDiff: (props: MockProps) => {
    seen.fileDiffs.push(props);
    return <div data-testid="file-diff"><button type="button" onClick={() => props.options?.onGutterUtilityClick?.(seen.range)}>gutter file diff</button>{props.lineAnnotations?.map((a) => <div key={`${a.side}${String(a.lineNumber)}`}>{props.renderAnnotation?.(a, props.fileDiff)}</div>)}</div>;
  },
  CodeView: forwardRef(function CodeView(props: MockProps & { items: DiffItem[]; renderCustomHeader(item: unknown): ReactNode; containerRef?: Ref<HTMLDivElement> }, ref) {
    useImperativeHandle(ref, () => ({ scrollTo: seen.scrollTo, getInstance: () => undefined }));
    seen.codeView = props;
    return <div data-testid="code-view" ref={props.containerRef} tabIndex={-1}>{props.items.map((item) => <div key={item.id}>{props.renderCustomHeader(item)}{!item.collapsed && <><button type="button" onClick={() => props.options?.onGutterUtilityClick?.(seen.range, { item })}>gutter code view</button>{item.annotations?.map((a) => <div key={`${a.side}${String(a.lineNumber)}`}>{props.renderAnnotation?.(a, item.fileDiff, item)}</div>)}</>}</div>)}</div>;
  }),
}));

const BASE = numbered("l", 20);
const WITH_X = [...BASE.slice(0, 5), "X", ...BASE.slice(5)];
const WITHOUT_L12 = WITH_X.filter((l) => l !== "l12");
const TOOL_1 = filePatch({ path: "f.ts", before: BASE, after: WITH_X });
const TOOL_2 = filePatch({ path: "f.ts", before: WITH_X, after: WITHOUT_L12 });
const ALL = filePatch({ path: "f.ts", before: BASE, after: WITHOUT_L12 });
const worktreeFiles: WorktreeChange[] = [{ path: "f.ts", old_path: null, status: "modified", marker: null, totals: { additions: 1, deletions: 1, binary_files: 0 }, patch: ALL }];

let nextId = 0;
function Harness({ children, focus = null }: { children: ReactNode; focus?: DiffReviewValue["focus"] }) {
  const [comments, setComments] = useState<PendingComment[]>([]);
  const chain = useMemo<ToolPatch[]>(() => [{ id: "tool-1", files: parsePatch(TOOL_1) }, { id: "tool-2", files: parsePatch(TOOL_2) }], []);
  const worktree = useMemo(() => parseWorktreeSnapshot(false, [ALL]), []);
  const value = useMemo<DiffReviewValue>(() => ({
    comments: comments.filter((c) => c.kind === "diff"), placements: computePlacements(comments, chain, worktree), chain, worktree, focus,
    addComment: (input) => { const c = createDiffComment({ ...input, id: `c${String(nextId++)}` }); if (c) setComments((cur) => [...cur, c]); },
    updateComment: (id, body) => { setComments((cur) => cur.map((c) => (c.id === id ? { ...c, body } : c))); },
    removeComment: (id) => { setComments((cur) => cur.filter((c) => c.id !== id)); },
  }), [comments, chain, worktree, focus]);
  return <DiffReviewContext.Provider value={value}>{children}</DiffReviewContext.Provider>;
}

function AllChangesView(props: Omit<AllChangesViewProps, "parsedPatches">) {
  const parsedPatches = useMemo(() => preparePatches({ kind: "patch", patches: props.files.map((f) => (f.marker ? "" : f.patch)), review: true }), [props.files]);
  return <AllChangesRenderer {...props} parsedPatches={parsedPatches} />;
}

const lastFileDiff = () => required(seen.fileDiffs.at(-1));
const codeView = () => required(seen.codeView);
const codeItem = () => required(codeView().items?.[0]);
const addComment = (button: string, body: string) => {
  fireEvent.click(screen.getByRole("button", { name: button }));
  fireEvent.change(screen.getByRole("textbox", { name: "New diff comment" }), { target: { value: body } });
  fireEvent.click(screen.getByRole("button", { name: "Add comment" }));
};

describe("diff review across PatchFiles and AllChangesView", () => {
  beforeEach(() => { seen.scrollTo.mockReset(); seen.fileDiffs.length = 0; seen.codeView = null; seen.range = { start: 6, end: 6, side: "additions" }; nextId = 0; });

  const renderBoth = (focus: DiffReviewValue["focus"] = null) =>
    render(<Harness focus={focus}><PatchFiles patch={TOOL_1} review={{ toolUseId: "tool-1", toolName: "Edit" }} /><AllChangesView files={worktreeFiles} jumpTarget={null} onOpen={vi.fn()} /></Harness>);

  it("enables review gutter/selection only when review is present, and syncs add/edit/remove", () => {
    renderBoth();
    expect(lastFileDiff().options?.enableGutterUtility).toBe(true);
    expect(codeView().options?.enableLineSelection).toBe(true);
    addComment("gutter file diff", "Why X?");
    expect(lastFileDiff().lineAnnotations).toEqual([{ side: "additions", lineNumber: 6, metadata: { commentIds: ["c0"], draft: false } }]);
    expect(codeItem().annotations).toEqual([{ side: "additions", lineNumber: 6, metadata: { commentIds: ["c0"], draft: false } }]);
    fireEvent.click(required(screen.getAllByRole("button", { name: "Edit diff comment" })[0]));
    fireEvent.change(screen.getByRole("textbox", { name: "Edit comment" }), { target: { value: "Explain X" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(screen.getAllByText("Explain X")).toHaveLength(2);
    fireEvent.click(required(screen.getAllByRole("button", { name: "Remove diff comment" })[0]));
    expect(lastFileDiff().lineAnnotations).toEqual([]);
    expect(codeItem().annotations).toEqual([]);
    seen.fileDiffs.length = 0;
    render(<PatchFiles patch={TOOL_1} />);
    expect(lastFileDiff().options?.enableGutterUtility).toBeUndefined();
  });

  it("maps deletions across tool calls, handles reversed ranges, and preserves comments through fold/focus", () => {
    const view = render(<Harness><PatchFiles patch={TOOL_2} review={{ toolUseId: "tool-2" }} /><AllChangesView files={worktreeFiles} jumpTarget={null} onOpen={vi.fn()} /></Harness>);
    seen.range = { start: 13, end: 13, side: "deletions" };
    addComment("gutter file diff", "Why remove l12?");
    expect(codeItem().annotations).toEqual([expect.objectContaining({ side: "deletions", lineNumber: 12 })]);
    seen.range = { start: 6, end: 5, side: "additions" };
    addComment("gutter code view", "Reversed range");
    expect(screen.getAllByText(/f\.ts:5-6 \(new\)/).length).toBeGreaterThanOrEqual(1);
    const toggle = screen.getByRole("button", { name: "Toggle diff for f.ts" });
    fireEvent.click(toggle);
    expect(codeItem().collapsed).toBe(true);
    view.rerender(<Harness focus={{ commentId: "c1", nonce: 1 }}><PatchFiles patch={TOOL_2} review={{ toolUseId: "tool-2" }} /><AllChangesView files={worktreeFiles} jumpTarget={null} onOpen={vi.fn()} /></Harness>);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    expect(seen.scrollTo).toHaveBeenCalledWith(expect.objectContaining({ type: "line", id: "f.ts", lineNumber: 6 }));
    act(() => codeView().onSelectedLinesChange?.({ id: "f.ts", range: { start: 5, end: 6, side: "additions" } }));
    fireEvent.click(screen.getByRole("button", { name: "gutter code view" }));
    fireEvent.click(toggle);
    expect(codeView().selectedLines).toBeNull();
    expect(screen.queryByRole("textbox", { name: "New diff comment" })).toBeNull();
  });
});

describe("Changes keyboard cursor and gap expansion", () => {
  const G = filePatch({ path: "g.ts", before: ["g1"], after: ["g1", "g2"] });
  const keyboardFiles: WorktreeChange[] = [required(worktreeFiles[0]), { ...required(worktreeFiles[0]), path: "g.ts", patch: G }];
  const actions = {
    canAsk: true, select: vi.fn(), discuss: vi.fn(() => Promise.resolve(true)), discussEntity: vi.fn(() => Promise.resolve()),
    attach: vi.fn(), reopen: vi.fn(), send: vi.fn(), cancel: vi.fn(), deleteDiscussion: vi.fn(async () => {}),
    reconcile: vi.fn(), toggleCollapsed: vi.fn(), focusTaken: vi.fn(), discussGithub: vi.fn(() => Promise.resolve({ opened: true as const, id: "d-1" })),
    attachThread: vi.fn(), canAttachGithub: false, attachGithub: vi.fn(), revealed: vi.fn(), draft: vi.fn(() => EMPTY_DISCUSSION_DRAFT),
    setDraft: vi.fn(), linkedTo: vi.fn(() => []), revealGithub: vi.fn(), link: vi.fn(async () => {}), unlink: vi.fn(),
  } satisfies DiscussionActions;
  const writeText = vi.fn(() => Promise.resolve());
  const onExit = vi.fn();
  const press = (key: string, init: Record<string, unknown> = {}) => fireEvent.keyDown(required(document.activeElement), { key, ...init });

  beforeEach(() => {
    seen.scrollTo.mockReset(); seen.codeView = null; writeText.mockClear(); onExit.mockClear();
    for (const a of Object.values(actions)) if (typeof a === "function") a.mockClear();
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
  });

  function renderChanges(opts: { diffStyle?: "unified" | "split"; loadSides?: AllChangesViewProps["loadSides"] } = {}) {
    function Viewed() {
      const [viewed, setViewed] = useState<ReadonlySet<string>>(new Set());
      return <AllChangesView files={keyboardFiles} jumpTarget={null} onOpen={vi.fn()} onExit={onExit} diffStyle={opts.diffStyle} loadSides={opts.loadSides} viewedPaths={viewed} onViewedChange={(p, v) => { setViewed((c) => { const n = new Set(c); if (v) n.add(p); else n.delete(p); return n; }); }} />;
    }
    render(<Harness><SelectionDiscussionActionsContext.Provider value={actions}><Viewed /></SelectionDiscussionActionsContext.Provider></Harness>);
    const group = screen.getByRole("group", { name: "Code diff selection" });
    act(() => { group.focus(); });
    return group;
  }

  it("copies ranges (yielding to shadow selection), switches split columns, marks viewed, and steps out on Esc", () => {
    const group = renderChanges({ diffStyle: "split" });
    press("ArrowDown"); press("ArrowDown", { shiftKey: true }); press("c", { metaKey: true });
    expect(writeText).toHaveBeenCalledWith("l3\nl4");
    const host = document.createElement(DIFFS_TAG_NAME); group.append(host);
    const root = host.shadowRoot ?? host.attachShadow({ mode: "open" });
    const div = document.createElement("div"); const txt = document.createTextNode("const x = 1;"); div.append(txt); root.append(div);
    const r = document.createRange(); r.setStart(txt, 0); r.setEnd(txt, 5);
    const sel = selectInShadowTreeLikeWebKit(r);
    expect(press("c", { metaKey: true })).toBe(true);
    expect(writeText).toHaveBeenCalledTimes(1);
    sel.mockRestore();
    press("Escape"); expect(onExit).not.toHaveBeenCalled();
    press("ArrowLeft"); expect(codeView().selectedLines).toEqual({ id: "f.ts", range: { start: 4, end: 4, side: "deletions" } });
    press("v"); expect(codeView().selectedLines).toEqual({ id: "g.ts", range: { start: 1, end: 1, side: "additions" } });
    press("Escape"); expect(onExit).toHaveBeenCalledTimes(1);
  });

  it("discusses inline on Cmd+Enter, attaches on Cmd+Shift+Enter, and expands gaps on Enter (not wheel)", async () => {
    const side = (lines: string[]) => ({ kind: "text" as const, contents: `${lines.join("\n")}\n`, revision: "r" });
    const load = vi.fn(() => Promise.resolve({ old: side(BASE), new: side(WITHOUT_L12), semantic: null }));
    const group = renderChanges({ loadSides: load });
    press("ArrowDown"); await act(async () => {});
    expect(group).toHaveAttribute("data-line-cursor", "gap");
    const vBefore = required(codeItem().version);
    fireEvent.wheel(group, { deltaY: 400 }); await act(async () => {});
    expect(codeItem().version).toBe(vBefore);
    press("Enter"); await act(async () => {});
    expect(codeView().selectedLines).toEqual({ id: "f.ts", range: { start: 1, end: 1, side: "additions" } });
    press("ArrowDown"); press("ArrowDown"); press("c");
    const input = screen.getByRole("textbox", { name: "New diff comment" });
    fireEvent.change(input, { target: { value: "Why?" } });
    fireEvent.keyDown(input, { key: "Enter", metaKey: true });
    expect(actions.discuss).toHaveBeenCalledWith(expect.objectContaining({ path: "f.ts", startLine: 3 }), "Why?", []);
    press("Enter");
    const input2 = screen.getByRole("textbox", { name: "New diff comment" });
    fireEvent.change(input2, { target: { value: "Look" } });
    fireEvent.keyDown(input2, { key: "Enter", metaKey: true, shiftKey: true });
    expect(actions.attach).toHaveBeenCalledWith(expect.objectContaining({ path: "f.ts", startLine: 3 }), false, "Look");
    expect(onExit).toHaveBeenCalledTimes(1);
  });
});
