import { act, cleanup, fireEvent, render, within } from "@testing-library/react";
import { forwardRef, useEffect, useImperativeHandle, useMemo, useState, type ReactNode, type Ref } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { CodeViewDiffItem } from "@pierre/diffs/react";
import type { WorktreeChange } from "../../../bindings";
import { required } from "../../../test/required";
import { parsePatch, type HunkRow } from "../../thread/toolChange/diffLineMapper";
import type { preparePatches } from "../../thread/toolChange/preparePatches";
import AllChangesView, { type JumpTarget } from "./AllChangesView";
import { LINE_FOCUS_ATTRIBUTE } from "./lineFocus";
import { stepFocus, stepStart, type WalkStep } from "./hunkWalk/walkSteps";
import { drawComparison } from "./walkFocus.fixture";

const scrollTo = vi.fn();
const rowsByPath = new Map<string, readonly HunkRow[]>();
const drawn = new Map<string, ReturnType<typeof draw>>();
const rowKey = (r: HunkRow) => `${r.kind}:${String(r.oldLine)}:${String(r.newLine)}`;

vi.mock("@pierre/diffs/react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@pierre/diffs/react")>()),
  CodeView: forwardRef(function CodeView(props: { items: readonly CodeViewDiffItem[]; options: { onPostRender?(n: HTMLElement, i: unknown): void }; renderCustomHeader(i: CodeViewDiffItem): ReactNode; containerRef?: Ref<HTMLDivElement> }, ref) {
    const rendered = () => props.items.flatMap((item) => { if (item.collapsed) { drawn.delete(item.id); return []; } const known = drawn.get(item.id) ?? draw(item); drawn.set(item.id, known); return [known]; });
    useImperativeHandle(ref, () => ({ scrollTo, getInstance: () => ({ getRenderedItems: rendered }) }));
    useEffect(() => { for (const item of rendered()) props.options.onPostRender?.(item.element, {}); });
    return <div ref={props.containerRef}>{props.items.map((item) => <section key={item.id} aria-label={`diff ${item.id}`} data-collapsed={item.collapsed ? "" : undefined}>{props.renderCustomHeader(item)}</section>)}</div>;
  }),
}));

function draw(item: CodeViewDiffItem) {
  const rows = rowsByPath.get(item.id) ?? [];
  const [element, col] = [document.createElement("div"), document.createElement("div")];
  col.setAttribute("data-code", ""); col.setAttribute("data-unified", "");
  rows.forEach((row, i) => { for (const cell of ["data-column-number", "data-line"]) { const n = document.createElement("div"); n.setAttribute(cell, ""); n.setAttribute("data-line-index", `${String(i)},${String(i)}`); n.dataset.row = rowKey(row); col.append(n); } });
  element.attachShadow({ mode: "open" }).append(col);
  return { id: item.id, type: "diff" as const, item, element, instance: { getLineIndex: (line: number, side: "additions" | "deletions") => { const idx = rows.findIndex((r) => (side === "additions" ? r.newLine : r.oldLine) === line); return idx < 0 ? undefined : [idx, idx]; } } };
}

interface Walked { jumpTarget: JumpTarget | null; step: WalkStep | null; }
function Changes({ files, parsed, walked }: { files: readonly WorktreeChange[]; parsed: ReturnType<typeof preparePatches>; walked: Walked }) {
  const [viewed, setViewed] = useState<ReadonlySet<string>>(new Set());
  const lineFocus = useMemo(() => walked.step && stepFocus(walked.step), [walked.step]);
  return (
    <AllChangesView files={files} parsedPatches={parsed} jumpTarget={walked.jumpTarget} lineFocus={lineFocus} onOpen={() => {}} viewedPaths={viewed}
      onViewedChange={(p, on) => { setViewed((cur) => { const next = new Set(cur); if (on) next.add(p); else next.delete(p); return next; }); }} />
  );
}

beforeEach(() => { scrollTo.mockReset(); vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => { cb(0); return 0; }); vi.stubGlobal("cancelAnimationFrame", () => {}); });
afterEach(() => { cleanup(); rowsByPath.clear(); drawn.clear(); vi.unstubAllGlobals(); });

test("walk moves scroll the diff to the step, open its file, and focus exactly its rows", () => {
  hegel.test((tc) => {
    const { files, parsed, steps } = drawComparison(tc);
    rowsByPath.clear(); drawn.clear();
    for (const f of files) rowsByPath.set(f.path, parsePatch(f.patch).flatMap((p) => p.hunks.flatMap((h) => h.rows)));
    let [nonce, index] = [0, 0];
    const walkTo = (to: number): Walked => { index = to; const step = required(steps[to]); return { step, jumpTarget: { ...stepStart(step), nonce: ++nonce, keep: true, smooth: true } }; };
    const view = render(<Changes files={files} parsed={parsed} walked={walkTo(0)} />);
    const header = (p: string) => required(view.container.querySelector<HTMLElement>(`[data-changes-path="${CSS.escape(p)}"]`));
    const expectFocus = () => {
      const step = required(steps[index]); const own = new Set(step.rows.map(rowKey));
      expect(view.container.querySelectorAll("section[aria-label^='diff ']").length).toBe(files.length);
      expect(view.container.querySelector(".changes-line-focus")).not.toBeNull();
      for (const item of drawn.values()) for (const row of required(item.element.shadowRoot).querySelectorAll<HTMLElement>("[data-line]")) {
        const marked = row.hasAttribute(LINE_FOCUS_ATTRIBUTE);
        expect(required(row.previousElementSibling).hasAttribute(LINE_FOCUS_ATTRIBUTE)).toBe(marked);
        expect(marked).toBe(item.id === step.path && own.has(required(row.dataset.row)));
      }
    };
    const expectMoved = () => {
      const step = required(steps[index]); const start = stepStart(step);
      expect(scrollTo).toHaveBeenLastCalledWith({ type: "line", id: step.path, lineNumber: start.line, side: start.side === "old" ? "deletions" : "additions", align: "start", behavior: "smooth-auto" });
      expect(within(header(step.path)).getByRole("button", { name: `Toggle diff for ${step.path}` })).toHaveAttribute("aria-expanded", "true");
      expect(header(step.path).querySelector(".changes-viewed-button")).toHaveAttribute("aria-pressed", "false");
    };
    act(() => {}); expectMoved(); expectFocus();
    for (let n = tc.draw(gs.integers({ minValue: 1, maxValue: 10 })); n > 0; n--) {
      const action = tc.draw(gs.sampledFrom(["move", "pick", "fold", "viewed"] as const));
      if (action === "move" || action === "pick") {
        const to = action === "pick" ? tc.draw(gs.integers({ minValue: 0, maxValue: steps.length - 1 })) : Math.min(Math.max(index + (tc.draw(gs.booleans()) ? 1 : -1), 0), steps.length - 1);
        view.rerender(<Changes files={files} parsed={parsed} walked={walkTo(to)} />); act(() => {}); expectMoved();
      } else {
        const path = tc.draw(gs.sampledFrom(files.map((f) => f.path)));
        act(() => { fireEvent.click(within(header(path)).getByRole("button", { name: action === "fold" ? `Toggle diff for ${path}` : /^(✓ )?Viewed$/ })); });
      }
      expectFocus();
    }
  }, { testCases: 60 });
});
