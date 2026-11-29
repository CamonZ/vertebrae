import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { MappedReviewThread, ReviewMappingStatus } from "../../bindings";
import type { DiffCommentHome } from "./assistantTextComments";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";
import { parsePatch } from "../thread/toolChange/diffLineMapper";
import {
  captureCodeSelection,
  discussionList,
  drawnOn,
  SelectionDiscussions,
  THREAD_PLACES,
  type DiscussionLink,
  type SelectionThread,
  type ThreadPlace,
} from "./selectionDiscussions";

/*
 * The side column's Discussions invariant (db5160ff, criterion 3): through
 * any sequence of new threads, catalog refreshes (the anchors re-mapped
 * against the current Changes) and removals,
 *
 * - every thread is listed exactly once, and the count is the list length;
 * - each is grouped where it is drawn, by line (creation order on a tie):
 *   detached first;
 * - Changes draws exactly the threads grouped "In Changes", and a Changes
 *   thread is never drawn on a tool call's patch in the transcript.
 *
 * Discussions linked to GitHub review threads (154704b4) are peers on the
 * line: drawn at their own anchor and moved by a mapping like any other,
 * whatever they read or posted. Links are added and removed without moving
 * the discussion, `linkedTo` answers every discussion linked to a thread,
 * Changes is asked for a GitHub thread without opening anything, and every
 * discussion keeps its unsent draft through close and reopen until it is
 * removed.
 *
 * The model derives each thread's place from the mapping it last received,
 * not from the controller's statuses.
 */

/** Lines 1–3 of each side are changed rows of `a` and `b`; 4–5 are outside. */
const patch = (path: string) =>
  `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1,3 +1,3 @@\n-o1\n-o2\n-o3\n+n1\n+n2\n+n3\n`;
const FILES = parsePatch(patch("a") + patch("b"));
const PATHS = ["a", "b"];
const ROWS = 3;
const snapshot: WorktreeSnapshot = { wholeBranch: true, files: FILES };
type Side = "old" | "new";

type Kind = "worktree" | "tool" | "file";
const KINDS: Kind[] = ["worktree", "tool", "file"];
const GITHUB_THREADS = ["PRRT_a", "PRRT_b"];
const TOOL_USE = "tu-1";

function thread(
  id: string,
  kind: Kind,
  links: DiscussionLink[],
  path: string,
  side: Side
): SelectionThread {
  const home: DiffCommentHome =
    kind === "tool"
      ? { kind: "tool_call", toolUseId: TOOL_USE }
      : { kind: "worktree", wholeBranch: true };
  const captured = captureCodeSelection(
    FILES[PATHS.indexOf(path)],
    { start: 1, end: 1, side: side === "old" ? "deletions" : "additions" },
    home
  )!;
  const anchor =
    kind === "file"
      ? { ...captured, fullFile: { checkout: "/w", turn: null } }
      : captured;
  return {
    id,
    anchor,
    status: { kind: "inline" },
    git: {
      original: anchor,
      capture: { originalBlobId: "blob", originalCommitId: "commit" },
    },
    outdatedNoted: false,
    sessionId: null,
    links,
  };
}

/**
 * A link of either kind. A context link's comment is absent or null (the
 * same link either way); a posted one started the thread (no comment) or
 * names one of two replies.
 */
const drawLink = (tc: hegel.TestCase): DiscussionLink => {
  const threadId = tc.draw(gs.sampledFrom(GITHUB_THREADS));
  if (tc.draw(gs.booleans()))
    return tc.draw(gs.booleans())
      ? { kind: "context", threadId }
      : { kind: "context", threadId, commentId: null };
  const commentId = tc.draw(gs.sampledFrom([null, "PRRC_1", "PRRC_2"]));
  return { kind: "posted", threadId, commentId };
};

/** The model's identity of a link, apart from `sameLink`: no comment is null. */
const linkKey = ({ kind, threadId, commentId }: DiscussionLink) =>
  JSON.stringify([kind, threadId, commentId ?? null]);

/** Where a freshly asked thread of `kind` is drawn. */
const HOME_PLACE: Record<Kind, ThreadPlace> = {
  worktree: "changes",
  tool: "transcript",
  file: "document",
};

/** Where a mapping puts a thread; tool-call threads are not re-mapped. */
function mappedPlace(
  kind: Kind,
  status: ReviewMappingStatus,
  line: number
): ThreadPlace {
  if (kind === "tool") return "transcript";
  if (status !== "open") return "detached";
  if (kind === "file") return "document";
  return line <= ROWS ? "changes" : "detached";
}

interface Machine {
  controller: SelectionDiscussions;
  next: number;
  /** Model: live threads in creation order: kind, place, line and links. */
  live: {
    id: string;
    kind: Kind;
    place: ThreadPlace;
    path: string;
    side: Side;
    line: number;
    links: DiscussionLink[];
  }[];
  /** Model: unsent drafts by thread. */
  drafts: Map<string, string>;
  /** Model: the open discussion, and the GitHub thread Changes was asked for. */
  activeId: string | null;
  reveal: string | null;
}

const machine: hegel.stateful.StateMachine<Machine> = {
  rules: {
    add: (tc, m) => {
      const id = `t${m.next++}`;
      const kind = tc.draw(gs.sampledFrom<Kind>(KINDS));
      const links = tc.draw(gs.booleans()) ? [drawLink(tc)] : [];
      const path = tc.draw(gs.sampledFrom(PATHS));
      const side = tc.draw(gs.sampledFrom<Side>(["old", "new"]));
      m.controller.restore([thread(id, kind, links, path, side)]);
      m.live.push({
        id,
        kind,
        place: HOME_PLACE[kind],
        path,
        side,
        line: 1,
        links,
      });
    },
    refresh: (tc, m) => {
      tc.assume(m.live.length > 0);
      // A catalog refresh maps some of the threads against the snapshot.
      const mappings: MappedReviewThread[] = [];
      for (const entry of m.live) {
        if (!tc.draw(gs.booleans())) continue;
        const status = tc.draw(
          gs.sampledFrom<ReviewMappingStatus>([
            "open",
            "outdated",
            "unavailable",
          ])
        );
        const line = tc.draw(gs.integers({ minValue: 1, maxValue: ROWS + 2 }));
        mappings.push({ threadId: entry.id, startLine: line, line, status });
        entry.place = mappedPlace(entry.kind, status, line);
        if (entry.kind !== "tool" && status !== "unavailable")
          entry.line = status === "open" ? line : 1;
      }
      m.controller.reconcile(snapshot);
      m.controller.applyMappings(snapshot, mappings);
    },
    remove: (tc, m) => {
      tc.assume(m.live.length > 0);
      const index = tc.draw(
        gs.integers({ minValue: 0, maxValue: m.live.length - 1 })
      );
      const { id } = m.live[index];
      m.controller.remove(id);
      m.live.splice(index, 1);
      m.drafts.delete(id);
      if (m.activeId === id) m.activeId = null;
      expect(m.controller.draft(id)).toBe("");
    },
    draft: (tc, m) => {
      tc.assume(m.live.length > 0);
      const { id } = tc.draw(gs.sampledFrom(m.live));
      const text = tc.draw(gs.sampledFrom(["", "why?", "and here"]));
      m.controller.setDraft(id, text);
      if (text) m.drafts.set(id, text);
      else m.drafts.delete(id);
    },
    open: (tc, m) => {
      tc.assume(m.live.length > 0);
      const { id } = tc.draw(gs.sampledFrom(m.live));
      m.controller.reopen(id);
      m.activeId = id;
    },
    close: (_tc, m) => {
      m.controller.reopen(null);
      m.activeId = null;
    },
    link: (tc, m) => {
      tc.assume(m.live.length > 0);
      const entry = tc.draw(gs.sampledFrom(m.live));
      const link = drawLink(tc);
      m.controller.link(entry.id, [link, link]);
      if (!entry.links.some((kept) => linkKey(kept) === linkKey(link)))
        entry.links = [...entry.links, link];
    },
    unlink: (tc, m) => {
      tc.assume(m.live.length > 0);
      const entry = tc.draw(gs.sampledFrom(m.live));
      const link = drawLink(tc);
      m.controller.unlink(entry.id, link);
      entry.links = entry.links.filter(
        (kept) => linkKey(kept) !== linkKey(link)
      );
    },
    revealGithub: (tc, m) => {
      // Changes is asked for the thread; nothing is opened.
      const id = tc.draw(gs.sampledFrom([...GITHUB_THREADS, "PRRT_sent"]));
      m.controller.revealGithub(id);
      m.reveal = id;
    },
    revealed: (tc, m) => {
      const pending = m.controller.getSnapshot().reveal;
      tc.assume(pending !== null);
      m.controller.revealed(pending!.nonce + 1);
      expect(m.controller.getSnapshot().reveal).toEqual(pending);
      m.controller.revealed(pending!.nonce);
      m.reveal = null;
    },
  },
  invariants: {
    listedOnceWhereDrawn: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const { threads } = m.controller.getSnapshot();
        const groups = discussionList(threads);
        const listed = THREAD_PLACES.flatMap((place) =>
          groups[place].map((t) => t.id)
        );

        expect(threads).toHaveLength(m.live.length);
        expect(listed).toHaveLength(threads.length);
        for (const place of THREAD_PLACES)
          expect(groups[place].map((t) => t.id)).toEqual(
            m.live
              .filter((entry) => entry.place === place)
              .sort(
                (a, b) =>
                  PATHS.indexOf(a.path) - PATHS.indexOf(b.path) ||
                  (a.side === b.side ? 0 : a.side === "new" ? -1 : 1) ||
                  a.line - b.line
              )
              .map((entry) => entry.id)
          );
      },
    },
    draftsAndRevealKept: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const state = m.controller.getSnapshot();
        expect(state.activeId).toBe(m.activeId);
        expect(state.reveal?.githubThreadId ?? null).toBe(m.reveal);
        for (const { id } of m.live)
          expect(m.controller.draft(id)).toBe(m.drafts.get(id) ?? "");
      },
    },
    linksKept: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const { threads } = m.controller.getSnapshot();
        for (const [i, entry] of m.live.entries())
          expect(threads[i].links).toEqual(entry.links);
        for (const githubThreadId of GITHUB_THREADS)
          expect(
            m.controller.linkedTo(githubThreadId).map(({ id }) => id)
          ).toEqual(
            m.live
              .filter(({ links }) =>
                links.some(({ threadId }) => threadId === githubThreadId)
              )
              .map(({ id }) => id)
          );
      },
    },
    drawnWhereGrouped: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const anchors = m.controller.getAnchors();
        const drawn = m.live;
        expect(anchors.map((a) => a.id)).toEqual(
          drawn.map((entry) => entry.id)
        );
        for (const [i, anchor] of anchors.entries()) {
          const { place } = drawn[i];
          expect(drawnOn(anchor, { kind: "worktree" })).toBe(
            place === "changes"
          );
          expect(
            drawnOn(anchor, { kind: "tool_call", toolUseId: TOOL_USE })
          ).toBe(place === "transcript");
          expect(
            drawnOn(anchor, { kind: "tool_call", toolUseId: "other" })
          ).toBe(false);
        }
      },
    },
  },
};

test(
  "Discussions lists every thread once where it is drawn, and Changes draws only its own",
  () =>
    hegel.test(
      (tc) => {
        hegel.stateful.run(tc, machine, {
          controller: new SelectionDiscussions(),
          next: 0,
          live: [],
          drafts: new Map(),
          activeId: null,
          reveal: null,
        });
      },
      { testCases: 100 }
    ),
  // Stateful cases run ~20 ms each, several times that under a full run.
  30_000
);
