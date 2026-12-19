import { act, cleanup, fireEvent, render, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { CodeViewDiffItem } from "@pierre/diffs/react";
import { required } from "../../../test/required";
import { parsePatch } from "../../thread/toolChange/diffLineMapper";
import AllChangesView from "./AllChangesView";
import { ComparisonScores } from "./comparisonScores";
import { HunkRead } from "./hunkWalk/HunkRead";
import { drawScores, type DrawnScores, type ExpectedDot, type Marked } from "./scoreDots.fixture";
import { draw, drawn, forgetDrawn, rowKey, rowsByPath } from "./scoreDots.pierre.fixture";
import { SignalChips } from "./signals/SignalChip";
import { drawComparison } from "./walkFocus.fixture";

vi.mock("@pierre/diffs/react", async (orig) => ({ ...(await orig<typeof import("@pierre/diffs/react")>()), CodeView: (await import("./PierreStandIn.fixture")).CodeView }));
const FILE_DOT = "file";
interface World extends DrawnScores { view: ReturnType<typeof render>; paths: readonly string[]; opened: Map<string, string>; rerender: () => void; }
const rowOf = (m: Marked) => { const r = rowsByPath.get(m.path)?.find((x) => (m.side === "additions" ? x.newLine : x.oldLine) === m.line); return r && rowKey(r); };
const settle = (fn: () => void) => act(() => { fn(); return Promise.resolve(); });
const section = (w: World, path: string) => required(w.view.container.querySelector<HTMLElement>(`section[aria-label="diff ${CSS.escape(path)}"]`));
const fileDot = (w: World, path: string) => within(section(w, path)).queryByRole("button", { name: "Model’s read of this file" });
const lineDots = (path: string) => [...required(drawn.get(path)?.element.shadowRoot).querySelectorAll<HTMLButtonElement>("[data-score-dot]")];
const dotFor = (w: World, path: string, key: string) => key === FILE_DOT ? fileDot(w, path) : lineDots(path).find((d) => required(d.parentElement).dataset.row === rowOf(required(w.expected.get(key))));
const readsOf = (w: World, path: string) => within(section(w, path)).queryAllByRole("region", { name: /^Model’s read of/ });
const expectFocused = (el: HTMLElement) => { expect((el.getRootNode() as Document | ShadowRoot).activeElement).toBe(el); };

function expectWalkRead(w: World, read: HTMLElement, at: ExpectedDot) {
  const walk = render(<ComparisonScores.Provider value={w.scores}>{at.step && <HunkRead step={at.step} opensFile={false} />}</ComparisonScores.Provider>);
  const fnChips = render(<>{at.fn && <SignalChips signals={at.fn.signals} label="Signals" />}</>);
  const wDoing = walk.container.querySelector<HTMLElement>(".hunk-read-doing"), dDoing = read.querySelector<HTMLElement>(".hunk-read-doing");
  expect([dDoing?.firstChild?.textContent, dDoing?.dataset.band]).toEqual([wDoing?.firstChild?.textContent, wDoing?.dataset.band]);
  if (wDoing) expect(wDoing.title).toContain(required(read.querySelector(".hunk-read-meaning")).textContent);
  const pips = (r: ParentNode) => { const d = r.querySelector(".hunk-read-dots"); return d && [d.getAttribute("aria-label"), d.textContent]; };
  const chips = (r: HTMLElement) => within(r).queryAllByRole("button").filter((b) => b.hasAttribute("aria-haspopup")).map((c) => c.textContent);
  expect([pips(read), chips(read)]).toEqual([pips(walk.container), chips(fnChips.container)]);
  walk.unmount(); fnChips.unmount();
}
function expectDots(w: World) {
  for (const path of w.paths) {
    const own = [...w.expected.values()].filter((m) => m.path === path), dots = lineDots(path), header = fileDot(w, path), open = w.opened.get(path), reads = readsOf(w, path);
    expect(dots.map((d) => required(d.parentElement).dataset.row).sort()).toEqual(own.map((m) => required(rowOf(m))).sort());
    for (const d of dots) expect(d.parentElement).toHaveAttribute("data-column-number");
    expect([header !== null, reads.length]).toEqual([w.firingFiles.has(path), open ? 1 : 0]);
    expect([...dots, ...(header ? [header] : [])].filter((d) => d.getAttribute("aria-expanded") === "true")).toEqual(open ? [dotFor(w, path, open)] : []);
    if (open === FILE_DOT) expect(within(required(reads[0])).getByRole("group", { name: "Whole file signals" })).toBeInTheDocument();
    else if (open) expectWalkRead(w, required(reads[0]), required(w.expected.get(open)));
  }
}
async function stepAction(w: World, path: string, tc: hegel.TestCase) {
  const actKind = tc.draw(gs.sampledFrom(["click", "escape", "recycle"] as const));
  if (actKind === "click") {
    const keys = [...[...w.expected].flatMap(([k, m]) => (m.path === path ? [k] : [])), ...(w.firingFiles.has(path) ? [FILE_DOT] : [])];
    if (!keys.length) return;
    const key = tc.draw(gs.sampledFrom(keys));
    await settle(() => fireEvent.click(required(dotFor(w, path, key))));
    if (w.opened.get(path) === key) w.opened.delete(path); else w.opened.set(path, key);
    expectFocused(required(dotFor(w, path, key)));
  } else if (actKind === "escape") {
    const key = w.opened.get(path);
    if (!key) return;
    await settle(() => fireEvent.keyDown(required(readsOf(w, path)[0]), { key: "Escape" }));
    w.opened.delete(path); expectFocused(required(dotFor(w, path, key)));
  } else {
    const fresh = draw({ id: path } as CodeViewDiffItem);
    required(required(drawn.get(path)).element.shadowRoot).replaceChildren(...required(fresh.element.shadowRoot).childNodes);
    fresh.element.remove(); await settle(w.rerender);
  }
}

beforeEach(() => { vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => { cb(0); return 0; }); vi.stubGlobal("cancelAnimationFrame", () => {}); });
afterEach(() => { cleanup(); rowsByPath.clear(); forgetDrawn(); vi.unstubAllGlobals(); });

test("dots mark scored hunks/functions/files, toggle reads with focus, and survive row recycling", () => hegel.testAsync(async (tc) => {
  cleanup(); rowsByPath.clear(); forgetDrawn();
  const { files, parsed, steps } = drawComparison(tc);
  for (const f of files) rowsByPath.set(f.path, parsePatch(f.patch).flatMap((p) => p.hunks.flatMap((h) => h.rows)));
  const drawnScores = drawScores(tc, files, steps, (p) => rowsByPath.get(p) ?? []);
  const changes = () => <ComparisonScores.Provider value={drawnScores.scores}><AllChangesView files={files} parsedPatches={parsed} jumpTarget={null} onOpen={() => {}} /></ComparisonScores.Provider>;
  const view = render(changes());
  const w: World = { ...drawnScores, view, paths: files.map((f) => f.path), opened: new Map(), rerender: () => { view.rerender(changes()); } };
  await settle(() => {}); expectDots(w);
  for (let n = tc.draw(gs.integers({ minValue: 1, maxValue: 8 })); n > 0; n--) { await stepAction(w, tc.draw(gs.sampledFrom(w.paths)), tc); expectDots(w); }
}, { testCases: 40 }), 60_000);
