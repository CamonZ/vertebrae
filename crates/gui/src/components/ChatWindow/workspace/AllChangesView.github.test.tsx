import { required } from "../../../test/required";
import { changesCursor } from "../../../stores/uiSelectors";
import { useUIStore } from "../../../stores/uiStore";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { forwardRef, useEffect, useImperativeHandle, useMemo, useRef, type ReactNode, type Ref } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CodeViewDiffItem } from "@pierre/diffs/react";
import AllChangesRenderer from "./AllChangesView";
import { preparePatches } from "../../thread/toolChange/preparePatches";
import type { WorktreeChange } from "../../../bindings";
import { buildReviewModel, type GithubReviewModel } from "./githubReview/model";
import { anchored, at, outdated, reviewThread } from "./githubReview/fixture";
import { useReviewController } from "./githubReview/useReviewController";

const scrollTo = vi.fn();
const drawRows = (root: ShadowRoot) => {
  const rows = Array.from({ length: 20 }, (_, i) => [0, 1].map((s) => `<div data-line="${String(i + 1)}" data-line-index="${String(i + 1)},${String(s)}">line ${String(i + 1)}</div>`).join("")).join("");
  root.innerHTML = `<div data-code="" data-unified=""><div data-content="">${rows}</div></div>`;
};
type Item = CodeViewDiffItem<{ commentIds: string[] }>;
type MockProps = { items: readonly Item[]; options: { onPostRender?(node: HTMLElement, instance: unknown): void }; renderCustomHeader(item: Item): ReactNode; renderAnnotation?(...args: unknown[]): ReactNode; containerRef?: Ref<HTMLDivElement> };

vi.mock("@pierre/diffs/react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@pierre/diffs/react")>()),
  CodeView: forwardRef(function CodeView(props: MockProps, ref) {
    const st = useMemo(() => ({ instances: new Map<string, object>(), hosts: new Map<string, HTMLElement>(), sigs: new Map<string, string>(), listed: new Set<string>() }), []);
    const all = () => props.items.map((item) => {
      if (!st.instances.has(item.id)) st.instances.set(item.id, { getLineIndex: (l: number, s: string) => [l, s === "additions" ? 1 : 0] });
      return { id: item.id, type: "diff", item, instance: st.instances.get(item.id), element: st.hosts.get(item.id) ?? document.body };
    });
    useImperativeHandle(ref, () => ({ scrollTo, getInstance: () => ({ getRenderedItems: () => all().filter((i) => st.listed.has(i.id)) }) }));
    useEffect(() => {
      for (const item of props.items) {
        const sig = JSON.stringify(item.annotations ?? []); const root = st.hosts.get(item.id)?.shadowRoot;
        if (root && st.sigs.get(item.id) !== sig) drawRows(root);
        st.sigs.set(item.id, sig);
      }
      for (const item of all()) { props.options.onPostRender?.(document.body, item.instance); st.listed.add(item.id); }
    });
    return (
      <div ref={props.containerRef}>
        {props.items.map((item) => (
          <section key={item.id} aria-label={`diff ${item.id}`}>
            <div data-test-rows="" ref={(n) => { if (n) { st.hosts.set(item.id, n); if (!n.shadowRoot) drawRows(n.attachShadow({ mode: "open" })); } }} />
            {props.renderCustomHeader(item)}
            {!item.collapsed && item.annotations?.map((a) => <div key={`${a.side}:${String(a.lineNumber)}`}>{props.renderAnnotation?.(a, item.fileDiff, item)}</div>)}
          </section>
        ))}
      </div>
    );
  }),
}));

const PATH = "src/lib.rs";
const files: WorktreeChange[] = [{ path: PATH, old_path: null, status: "modified", marker: null, totals: { additions: 1, deletions: 1, binary_files: 0 }, patch: "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -10,7 +10,7 @@\n a();\n b();\n c();\n-let total = 1;\n+let total = 2;\n d();\n e();\n f();\n" }];
const CHANGES = { sessionId: "session", worktreePath: "/work/demo-repo" };
const model = (): GithubReviewModel => buildReviewModel(7, [
  reviewThread("t1", { author: "alice", body: "Why 2?" }), reviewThread("t2", { author: "bob", body: "Needs a test." }),
  reviewThread("t3", { line: 15, originalLine: 14, body: "Rename this." }),
  reviewThread("first", { line: 10, originalLine: 10, resolved: true, body: "Settled.\nMore detail." }),
  reviewThread("old", { outdated: true, line: null, originalLine: 9, body: "Stale note." }),
], [at("t1", anchored(13)), at("t2", anchored(13)), at("t3", anchored(15, 14)), at("first", anchored(10)), at("old", outdated(9))], false);
function View({ review, label }: { review: GithubReviewModel; label: string }) {
  const pane = useRef<HTMLDivElement>(null);
  const parsedPatches = useMemo(() => preparePatches({ kind: "patch", patches: files.map((f) => f.patch), review: true }), []);
  const { diff } = useReviewController(review, pane, () => false);
  return <div ref={pane} tabIndex={-1} role="group" aria-label={label}><AllChangesRenderer files={files} parsedPatches={parsedPatches} jumpTarget={null} chatChanges={CHANGES} github={diff} /></div>;
}
const shadow = (s: HTMLElement) => required(required(within(s).getByRole("region", { name: `diff ${PATH}` }).querySelector("[data-test-rows]")).shadowRoot);
const marker = (l: number, s: HTMLElement) => shadow(s).querySelector<HTMLButtonElement>(`[data-line-index="${String(l)},1"] [data-gh-marker]`);
const cards = (s: HTMLElement) => within(s).queryAllByRole("region", { name: /^GitHub thread from/ });
const fire = async (fn: () => unknown) => { await act(async () => { fn(); }); };

beforeEach(() => { scrollTo.mockReset(); useUIStore.getState().forget(); vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => { cb(0); return 0; }); vi.stubGlobal("cancelAnimationFrame", () => {}); });
afterEach(() => vi.unstubAllGlobals());

describe("GitHub review threads in a diff", () => {
  it("handles stacked markers, keyboard open, Esc focus after redraws, drift, outdated, resolved, and multi-pane", async () => {
    useUIStore.getState().saveChanges(CHANGES.sessionId, CHANGES.worktreePath, { cursor: { path: PATH, range: { start: 11, end: 11, side: "additions" } } });
    const review = model();
    render(<><View review={review} label="left" /><View review={review} label="right" /></>);
    await act(async () => {});
    const left = screen.getByRole("group", { name: "left" }); const right = screen.getByRole("group", { name: "right" });

    const sel = within(left).getByRole("group", { name: "Code diff selection" });
    await fire(() => fireEvent.keyDown(sel, { key: "ArrowDown", altKey: true }));
    await fire(() => fireEvent.keyDown(sel, { key: "o" }));
    expect(cards(left)).toHaveLength(2);
    expect(required(marker(13, left))).toHaveAccessibleName("2 GitHub threads from alice, bob on line 13");
    await fire(() => fireEvent.keyDown(required(cards(left)[0]), { key: "Escape" }));
    expect(cards(left)).toHaveLength(1);
    expect(required(marker(13, left)).getRootNode()).toHaveProperty("activeElement", marker(13, left));
    expect(scrollTo).toHaveBeenLastCalledWith(expect.objectContaining({ type: "line", lineNumber: 13, align: "nearest" }));
    // The marker is on its line: the arrows go on from there.
    await fire(() => fireEvent.keyDown(required(marker(13, left)), { key: "ArrowDown", composed: true }));
    expect(changesCursor(CHANGES)).toMatchObject({ path: PATH, range: { start: 14, end: 14 } });
    const pill = within(left).getByRole("button", { name: /^Outdated 1/ });
    await fire(() => fireEvent.click(pill));
    const outCard = within(within(left).getByRole("group", { name: `Outdated GitHub threads in ${PATH}` })).getByRole("region");
    expect(outCard).toHaveTextContent("Stale note.");
    await fire(() => fireEvent.keyDown(outCard, { key: "Escape" }));
    expect(pill).toHaveFocus();
    await fire(() => fireEvent.click(required(marker(10, left))));
    expect(changesCursor(CHANGES)).toMatchObject({ path: PATH, range: { start: 10, end: 10 } });
    const line10 = within(left).getByRole("group", { name: "GitHub threads on line 10" });
    expect(within(line10).queryByText(/More detail/)).toBeNull();
    await fire(() => fireEvent.click(within(line10).getByRole("button", { name: "Show" })));
    expect(line10).toHaveTextContent("More detail.");
    const moved = required(marker(15, right));
    expect(moved.querySelector('[data-gh-drift="moved"]')).not.toBeNull();
    await fire(() => fireEvent.click(moved));
    expect(within(right).getByText(/Published on line 14; your local edits moved it 1 line down/)).toBeInTheDocument();
    await fire(() => fireEvent.keyDown(required(cards(right)[0]), { key: "Escape" }));
    expect(required(marker(15, right)).getRootNode()).toHaveProperty("activeElement", marker(15, right));
    expect(required(marker(15, left)).getRootNode()).toHaveProperty("activeElement", null);
  });
});
