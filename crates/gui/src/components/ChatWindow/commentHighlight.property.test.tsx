import { required } from "../../test/required";
import { act, cleanup, render } from "@testing-library/react";
import { useRef } from "react";
import { afterEach, beforeEach, describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";
import { ACTIVE_HIGHLIGHT, PENDING_HIGHLIGHT, findQuoteRange, useCommentHighlights } from "./commentHighlight";
import type { PendingTextComment } from "./assistantTextComments";

const WORDS = ["alpha", "beta", "the", "parser", "x", "(a)", "ok."];
const strip = (s: string) => s.replace(/\s+/g, "");

function drawResponse(tc: TestCase, id: string): HTMLElement {
  const response = document.createElement("div");
  response.dataset.localChatAssistantResponseId = id;
  for (let i = 0, n = tc.draw(gs.integers({ minValue: 1, maxValue: 30 })); i < n; i++) {
    const word = tc.draw(gs.sampledFrom(WORDS)), wrap = tc.draw(gs.sampledFrom(["", "", "strong", "code", "p", "li"]));
    response.append(wrap ? Object.assign(document.createElement(wrap), { textContent: word }) : document.createTextNode(word));
    const gap = tc.draw(gs.sampledFrom(["", " ", "\n", "  "]));
    if (gap) response.append(document.createTextNode(gap));
  }
  return response;
}

describe("findQuoteRange", () => {
  test("covers the exact quote at the context-identified occurrence and ignores other responses", () => {
    hegel.test((tc) => {
      const root = document.createElement("div"), response = drawResponse(tc, "r1");
      root.append(response); document.body.append(root);
      try {
        const text = response.textContent ?? "";
        tc.assume(strip(text).length > 0);
        const start = tc.draw(gs.integers({ minValue: 0, maxValue: text.length - 1 })), end = tc.draw(gs.integers({ minValue: start + 1, maxValue: text.length }));
        const reflow = (p: string) => p.replace(/\s+/g, () => tc.draw(gs.sampledFrom([" ", "\n", "\n\n"])));
        const capture = { quote: reflow(text.slice(start, end)), contextBefore: reflow(text.slice(Math.max(0, start - 80), start)), contextAfter: reflow(text.slice(end, end + 80)) };
        tc.assume(strip(capture.quote).length > 0);
        const range = required(findQuoteRange(root, { responseId: "r1", ...capture }));
        expect(strip(range.toString())).toBe(strip(capture.quote));
        expect(response.contains(range.commonAncestorContainer)).toBe(true);
        expect(findQuoteRange(root, { responseId: "r2", ...capture })).toBe(null);

        const dense = strip(text), win = strip(capture.contextBefore) + strip(capture.quote) + strip(capture.contextAfter), firstHit = dense.indexOf(win);
        if (firstHit >= 0 && dense.indexOf(win, firstHit + 1) === -1) {
          const prefix = document.createRange(); prefix.selectNodeContents(response); prefix.setEnd(range.startContainer, range.startOffset);
          expect(strip(prefix.toString()).length).toBe(strip(text.slice(0, start)).length);
        }
      } finally { root.remove(); }
    }, { testCases: 300 });
  });
});

class FakeHighlight extends Set<Range> {}
const registry = new Map<string, FakeHighlight>();
beforeEach(() => { registry.clear(); Object.assign(globalThis, { Highlight: FakeHighlight }); Object.defineProperty(CSS, "highlights", { configurable: true, value: registry }); });
afterEach(() => { cleanup(); delete (globalThis as { Highlight?: unknown }).Highlight; delete (CSS as { highlights?: unknown }).highlights; });

const QUOTES = [{ responseId: "r0", quote: "beta" }, { responseId: "r1", quote: "the parser" }, { responseId: "r2", quote: "(a)" }, { responseId: "r1", quote: "missing" }];
function Pane({ comments, activeId }: { comments: PendingTextComment[]; activeId: string | null }) {
  const ref = useRef<HTMLDivElement>(null);
  useCommentHighlights(ref, comments, activeId, comments);
  return <div ref={ref}>{["alpha beta", "the parser", "x (a) ok."].map((t, i) => <div key={i} data-local-chat-assistant-response-id={`r${String(i)}`}><p>{t}</p></div>)}</div>;
}

interface PaneModel { comments: PendingTextComment[]; activeId: string | null; view: ReturnType<typeof render> | null; }
interface Machine { panes: PaneModel[]; next: number; }
const show = (p: PaneModel) => { act(() => { const el = <Pane comments={p.comments} activeId={p.activeId} />; if (p.view) p.view.rerender(el); else p.view = render(el); }); };
const drawPane = (tc: TestCase, m: Machine) => required(m.panes[tc.draw(gs.integers({ minValue: 0, maxValue: 1 }))]);

const highlightMachine: hegel.stateful.StateMachine<Machine> = {
  rules: {
    add: (tc, m) => { const p = drawPane(tc, m); p.comments = [...p.comments, { kind: "text", id: `c${String(m.next++)}`, itemId: null, contextBefore: "", contextAfter: "", body: "b", ...tc.draw(gs.sampledFrom(QUOTES)) }]; if (p.view) show(p); },
    remove: (tc, m) => { const p = drawPane(tc, m); tc.assume(p.comments.length > 0); const idx = tc.draw(gs.integers({ minValue: 0, maxValue: p.comments.length - 1 })); p.comments = p.comments.filter((_, i) => i !== idx); if (p.view) show(p); },
    activate: (tc, m) => { const p = drawPane(tc, m); p.activeId = tc.draw(gs.sampledFrom([null, ...p.comments.map((c) => c.id)])); if (p.view) show(p); },
    mount: (tc, m) => { const p = drawPane(tc, m); tc.assume(p.view === null); show(p); },
    unmount: (tc, m) => { const p = drawPane(tc, m); tc.assume(p.view !== null); act(() => { required(p.view).unmount(); }); p.view = null; },
  },
  invariants: {
    highlightsMatchMountedPanes: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const exp = { pending: [] as string[], active: [] as string[] };
        for (const p of m.panes) {
          if (!p.view) continue;
          for (const c of p.comments) if (c.quote !== "missing") (c.id === p.activeId ? exp.active : exp.pending).push(c.quote);
        }
        const actual = (name: string) => [...(registry.get(name) ?? [])].map((r) => r.toString()).sort();
        expect(actual(PENDING_HIGHLIGHT)).toEqual(exp.pending.sort());
        expect(actual(ACTIVE_HIGHLIGHT)).toEqual(exp.active.sort());
      },
    },
  },
};

test("split panes each contribute their comments, and the active one only once", () => {
  hegel.test((tc) => {
    const machine: Machine = { next: 0, panes: [0, 1].map(() => ({ comments: [], activeId: null, view: null })) };
    try { hegel.stateful.run(tc, highlightMachine, machine, { stepCount: 30 }); }
    finally { for (const p of machine.panes) p.view?.unmount(); cleanup(); }
  }, { testCases: 60 });
});
