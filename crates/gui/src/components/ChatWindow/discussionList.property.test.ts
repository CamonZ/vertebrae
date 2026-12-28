import { required } from "../../test/required";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { MappedReviewThread, ReviewMappingStatus } from "../../bindings";
import { discussionList, drawnOn, SelectionDiscussions, THREAD_PLACES, type DiscussionLink, type ThreadPlace } from "./selectionDiscussions";
import { KINDS, PATHS, ROWS, TOOL_USE, thread, type Kind, type Side } from "./discussionFixture";

const GITHUB_THREADS = ["PRRT_a", "PRRT_b"];
const drawLink = (tc: hegel.TestCase): DiscussionLink => {
  const threadId = tc.draw(gs.sampledFrom(GITHUB_THREADS));
  if (tc.draw(gs.booleans())) return tc.draw(gs.booleans()) ? { kind: "context", threadId } : { kind: "context", threadId, commentId: null };
  return { kind: "posted", threadId, commentId: tc.draw(gs.sampledFrom([null, "PRRC_1", "PRRC_2"])) };
};
const linkKey = ({ kind, threadId, commentId }: DiscussionLink) => JSON.stringify([kind, threadId, commentId ?? null]);
const HOME_PLACE: Record<Kind, ThreadPlace> = { worktree: "detached", tool: "transcript", file: "document" };
const mappedPlace = (kind: Kind, status: ReviewMappingStatus): ThreadPlace =>
  kind === "file" && status !== "open" ? "detached" : HOME_PLACE[kind];

interface Machine {
  controller: SelectionDiscussions; next: number; activeId: string | null;
  live: { id: string; kind: Kind; place: ThreadPlace; path: string; side: Side; line: number; links: DiscussionLink[] }[];
  drafts: Map<string, string>;
}

const machine: hegel.stateful.StateMachine<Machine> = {
  rules: {
    add: (tc, m) => {
      const id = `t${String(m.next++)}`, kind = tc.draw(gs.sampledFrom<Kind>(KINDS));
      const links = tc.draw(gs.booleans()) ? [drawLink(tc)] : [], path = tc.draw(gs.sampledFrom(PATHS)), side = tc.draw(gs.sampledFrom<Side>(["old", "new"]));
      m.controller.restore([thread(id, kind, links, path, side)]);
      m.live.push({ id, kind, place: HOME_PLACE[kind], path, side, line: 1, links });
    },
    refresh: (tc, m) => {
      tc.assume(m.live.length > 0);
      const mappings: MappedReviewThread[] = [];
      for (const e of m.live) {
        if (!tc.draw(gs.booleans())) continue;
        const status = tc.draw(gs.sampledFrom<ReviewMappingStatus>(["open", "outdated", "unavailable"]));
        const line = tc.draw(gs.integers({ minValue: 1, maxValue: ROWS + 2 }));
        mappings.push({ threadId: e.id, startLine: line, line, status });
        e.place = mappedPlace(e.kind, status);
        if (e.kind === "file" && status !== "unavailable") e.line = status === "open" ? line : 1;
      }
      m.controller.applyMappings(mappings);
    },
    remove: (tc, m) => {
      tc.assume(m.live.length > 0);
      const i = tc.draw(gs.integers({ minValue: 0, maxValue: m.live.length - 1 })), { id } = required(m.live[i]);
      m.controller.remove(id); m.live.splice(i, 1); m.drafts.delete(id);
      if (m.activeId === id) m.activeId = null;
      expect(m.controller.draft(id).question).toBe("");
    },
    draft: (tc, m) => {
      tc.assume(m.live.length > 0);
      const { id } = tc.draw(gs.sampledFrom(m.live)), text = tc.draw(gs.sampledFrom(["", "why?", "and here"]));
      m.controller.setDraft(id, { question: text, comments: [] });
      if (text) m.drafts.set(id, text); else m.drafts.delete(id);
    },
    open: (tc, m) => {
      tc.assume(m.live.length > 0);
      const { id } = tc.draw(gs.sampledFrom(m.live));
      m.controller.reopen(id); m.activeId = id;
    },
    close: (_tc, m) => { m.controller.reopen(null); m.activeId = null; },
    link: (tc, m) => {
      tc.assume(m.live.length > 0);
      const e = tc.draw(gs.sampledFrom(m.live)), link = drawLink(tc);
      m.controller.link(e.id, [link, link]);
      if (!e.links.some((k) => linkKey(k) === linkKey(link))) e.links = [...e.links, link];
    },
    unlink: (tc, m) => {
      tc.assume(m.live.length > 0);
      const e = tc.draw(gs.sampledFrom(m.live)), link = drawLink(tc);
      m.controller.unlink(e.id, link);
      e.links = e.links.filter((k) => linkKey(k) !== linkKey(link));
    },
  },
  invariants: {
    all: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const state = m.controller.getSnapshot(), groups = discussionList(state.threads);
        expect(state.threads).toHaveLength(m.live.length);
        expect(THREAD_PLACES.flatMap((p) => groups[p])).toHaveLength(state.threads.length);
        for (const place of THREAD_PLACES) {
          expect(groups[place].map((t) => t.id)).toEqual(
            m.live.filter((e) => e.place === place).sort((a, b) => PATHS.indexOf(a.path) - PATHS.indexOf(b.path) || (a.side === b.side ? 0 : a.side === "new" ? -1 : 1) || a.line - b.line).map((e) => e.id)
          );
        }
        expect(state.activeId).toBe(m.activeId);
        for (const [i, e] of m.live.entries()) { expect(m.controller.draft(e.id).question).toBe(m.drafts.get(e.id) ?? ""); expect(required(state.threads[i]).links).toEqual(e.links); }
        const anchors = m.controller.getAnchors();
        expect(anchors.map((a) => a.id)).toEqual(m.live.map((e) => e.id));
        for (const [i, a] of anchors.entries()) {
          const { place, kind } = required(m.live[i]);
          expect(drawnOn(a, { kind: "worktree" })).toBe(kind === "worktree");
          expect(drawnOn(a, { kind: "tool_call", toolUseId: TOOL_USE })).toBe(place === "transcript");
          expect(drawnOn(a, { kind: "tool_call", toolUseId: "other" })).toBe(false);
        }
      },
    },
  },
};

test("Discussions lists every thread once where it is drawn, and a branch-diff thread is listed as detached", () => {
  hegel.test((tc) => { hegel.stateful.run(tc, machine, { controller: new SelectionDiscussions(), next: 0, live: [], drafts: new Map(), activeId: null }); }, { testCases: 100 });
}, 30_000);
