import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type {
  ChangedSymbols,
  ReviewStoryAmendment,
} from "../../../../bindings";
import type { WalkStep } from "../hunkWalk/walkSteps";
import {
  NEW_SINCE_STORY,
  NOT_IN_STORY,
  amendStory,
  declarationPaths,
  parseReviewStory,
  storyFromDraft,
  storyHunks,
  storyWalk,
  type ReviewStory,
  type StoryRef,
  type StoryWalk,
} from "./reviewStory";

/*
 * The review story against the hunks it is laid over. Generated current
 * hunks (some identical, some sharing a declaration) and stories whose refs
 * name them exactly, by a declaration whose code changed, wrongly, or more
 * than once, then drafts and amendments as a model might return them.
 *
 * The walk (`storyWalk`):
 * - walks every current hunk exactly once, in chapters, none empty;
 * - keeps the story's chapters in its order and each chapter's hunks in
 *   its refs' order, the app's chapter last;
 * - lays a ref on a hunk with its hash (its why, at the hunk's current
 *   lines), else on one in its file and declaration, flagged changed;
 * - never gives a declaration's match a hunk a ref names exactly: for each
 *   hash, min(refs, hunks) of its hunks are matched exactly;
 * - drops the refs that find no hunk, and counts them;
 * - puts the hunks left, in source order and without a why, in a last
 *   chapter named for whether the head moved;
 * - groups the walk by chapter, each group together.
 *
 * Drafts (`storyFromDraft`) keep each named hunk once, drop unknown and
 * repeated ids and empty chapters, and leave out what the draft left out,
 * so the walk adds exactly those hunks. Amendments (`amendStory`) change
 * nothing already in the story, put each hunk they name once where they
 * say, drop the rest, and leave no hunk out of the walk. A kept story
 * reads back as itself; anything else reads as none.
 */

const PATHS = ["a.rs", "b.rs", "c.rs"];
const SCOPES = ["", "fn a", "impl X > fn b"];

interface Hunk {
  path: string;
  content: number;
  scope: string;
}

const fingerprint = (path: string, content: number | string) =>
  `fp:${path}:${content}`;

/** Synthetic steps: one added line each, at a line that orders them. */
const stepsOf = (hunks: readonly Hunk[]): WalkStep[] =>
  hunks.map(
    (hunk, i) =>
      ({
        id: `s${i}`,
        path: hunk.path,
        fingerprint: fingerprint(hunk.path, hunk.content),
        rows: [
          {
            kind: "add",
            text: `line ${hunk.content}`,
            oldLine: null,
            newLine: 10 * (i + 1),
            noNewline: false,
          },
        ],
      }) as unknown as WalkStep
  );

function drawHunks(tc: hegel.TestCase): Hunk[] {
  const count = tc.draw(gs.integers({ minValue: 1, maxValue: 10 }));
  return Array.from({ length: count }, () => ({
    path: tc.draw(gs.sampledFrom(PATHS)),
    content: tc.draw(gs.integers({ minValue: 0, maxValue: 3 })),
    scope: tc.draw(gs.sampledFrom(SCOPES)),
  }));
}

const scopeIn = (hunks: readonly Hunk[]) => (step: WalkStep) =>
  hunks[Number(step.id.slice(1))].scope;

/** A ref as a story kept it, each with its own why (`w<k>`). */
function drawRef(
  tc: hegel.TestCase,
  hunks: readonly Hunk[],
  made: readonly StoryRef[],
  k: number
): StoryRef {
  const kind = tc.draw(
    gs.sampledFrom(["exact", "changed", "unknown", "again"] as const)
  );
  const hunk =
    hunks[tc.draw(gs.integers({ minValue: 0, maxValue: hunks.length - 1 }))];
  const ref = (path: string, scope: string, hash: string): StoryRef => ({
    path,
    scope,
    hash,
    lines: { start: 1, end: 1 },
    why: `w${k}`,
  });
  if (kind === "again" && made.length)
    return {
      ...made[tc.draw(gs.integers({ minValue: 0, maxValue: made.length - 1 }))],
      why: `w${k}`,
    };
  if (kind === "changed")
    return ref(hunk.path, hunk.scope, fingerprint(hunk.path, "old"));
  if (kind === "unknown")
    return ref(
      tc.draw(gs.sampledFrom([...PATHS, "gone.rs"])),
      tc.draw(gs.sampledFrom(SCOPES)),
      fingerprint("gone.rs", tc.draw(gs.integers({ minValue: 0, maxValue: 3 })))
    );
  return ref(hunk.path, hunk.scope, fingerprint(hunk.path, hunk.content));
}

const PR = { owner: "o", repo: "r", number: 7 };

function drawStory(tc: hegel.TestCase, hunks: readonly Hunk[]): ReviewStory {
  const chapters = tc.draw(gs.integers({ minValue: 0, maxValue: 4 }));
  const made: StoryRef[] = [];
  return {
    version: 1,
    pr: PR,
    base: "base",
    head: tc.draw(gs.sampledFrom(["head", "old-head"])),
    model: "model",
    explanation: "It does things.",
    chapters: Array.from({ length: chapters }, (_, c) => ({
      title: `c${c}`,
      summary: `about c${c}`,
      refs: Array.from(
        { length: tc.draw(gs.integers({ minValue: 0, maxValue: 4 })) },
        () => {
          const ref = drawRef(tc, hunks, made, made.length);
          made.push(ref);
          return ref;
        }
      ),
    })),
  };
}

/** Every step walked exactly once, chapters non-empty, grouped together. */
function expectCovers(walk: StoryWalk, steps: readonly WalkStep[]) {
  const walked = walk.order.steps.map((step) => step.id);
  expect([...walked].sort()).toEqual(steps.map((step) => step.id).sort());
  expect(walk.chapters.every((chapter) => chapter.entries.length > 0)).toBe(
    true
  );
  expect(walked).toEqual(
    walk.chapters.flatMap((chapter) => chapter.entries.map((e) => e.step.id))
  );
  const groups = walk.order.steps.map((step) => walk.order.groupOf(step));
  walk.chapters.forEach((chapter, c) =>
    chapter.entries.forEach((entry) => {
      expect(walk.byStep.get(entry.step.id)?.chapter).toBe(c);
      expect(walk.order.groupOf(entry.step)).toBe(String(c));
    })
  );
  // A group, once left, never comes back.
  const seen = new Set<string>();
  groups.forEach((group, i) => {
    if (i > 0 && groups[i - 1] !== group) expect(seen.has(group)).toBe(false);
    seen.add(group);
  });
}

test("a story's walk takes every hunk once, laying each ref on its own hunk", () =>
  hegel.test(
    (tc) => {
      const hunks = drawHunks(tc);
      const steps = stepsOf(hunks);
      const story = drawStory(tc, hunks);
      const scopeOf = scopeIn(hunks);
      const walk = storyWalk(story, steps, scopeOf, "head");
      expectCovers(walk, steps);

      const refs = story.chapters.flatMap((chapter, c) =>
        chapter.refs.map((ref) => ({ ref, c }))
      );
      const byWhy = new Map(refs.map((each) => [each.ref.why, each]));
      const told = walk.chapters.filter((chapter) => chapter.kind === "story");
      expect(told.map((chapter) => chapter.number)).toEqual(
        told.map((_, n) => n + 1)
      );
      for (const chapter of walk.chapters)
        if (chapter.kind !== "story") expect(chapter.number).toBeNull();
      const app = walk.chapters.filter((chapter) => chapter.kind !== "story");

      // The story's chapters in its order, each hunk in its refs' order.
      expect(told.map((chapter) => chapter.title)).toEqual(
        story.chapters
          .map((chapter) => chapter.title)
          .filter((title) => told.some((chapter) => chapter.title === title))
      );
      let entries = 0;
      for (const chapter of told) {
        const order = chapter.entries.map((entry) => {
          const from = byWhy.get(entry.why!)!;
          expect(story.chapters[from.c].title).toBe(chapter.title);
          expect(entry.step.path).toBe(from.ref.path);
          if (entry.changed) {
            expect(from.ref.scope).not.toBe("");
            expect(scopeOf(entry.step)).toBe(from.ref.scope);
            expect(entry.step.fingerprint).not.toBe(from.ref.hash);
          } else expect(entry.step.fingerprint).toBe(from.ref.hash);
          return refs.indexOf(from);
        });
        expect(order).toEqual([...order].sort((a, b) => a - b));
        entries += order.length;
      }
      expect(walk.dropped).toBe(refs.length - entries);
      // The live story keeps exactly the shown refs, in their chapters, and
      // walks as the story does.
      expect(
        walk.live.chapters.map((chapter) => [
          chapter.title,
          chapter.refs.map((ref) => ref.why),
        ])
      ).toEqual(
        told.map((chapter) => [
          chapter.title,
          chapter.entries.map((entry) => entry.why),
        ])
      );
      expect(storyWalk(walk.live, steps, scopeOf, "head").order.steps).toEqual(
        walk.order.steps
      );

      // Exact matches first: no declaration's match takes a named hunk.
      for (const hash of new Set(steps.map((step) => step.fingerprint))) {
        const named = refs.filter((each) => each.ref.hash === hash).length;
        const present = steps.filter(
          (step) => step.fingerprint === hash
        ).length;
        const exact = told
          .flatMap((chapter) => chapter.entries)
          .filter((entry) => !entry.changed && entry.step.fingerprint === hash);
        expect(exact.length).toBe(Math.min(named, present));
      }

      // What is left goes last, in source order, named for the head.
      expect(app.length).toBeLessThanOrEqual(1);
      expect(walk.chapters.indexOf(app[0])).toBe(
        app.length ? walk.chapters.length - 1 : -1
      );
      const left = app[0]?.entries ?? [];
      expect(left.map((entry) => entry.step.id)).toEqual(
        walk.unplaced.map((step) => step.id)
      );
      expect(walk.unplaced.map((step) => step.id)).toEqual(
        steps.filter((step) => walk.unplaced.includes(step)).map((s) => s.id)
      );
      expect(left.every((entry) => entry.why === null && !entry.changed)).toBe(
        true
      );
      if (app[0])
        expect(app[0].title).toBe(
          story.head === "head" ? NOT_IN_STORY : NEW_SINCE_STORY
        );
    },
    { testCases: 400 }
  ));

test("after a push, unchanged hunks keep their why at their new lines", () =>
  hegel.test(
    (tc) => {
      const hunks = drawHunks(tc);
      const steps = stepsOf(hunks);
      // Written for every hunk, then the PR moves: hunks shift down, some
      // are rewritten in place, others appear.
      const story: ReviewStory = {
        version: 1,
        pr: PR,
        base: "b",
        head: "h1",
        model: "m",
        explanation: "",
        chapters: [
          {
            title: "all",
            summary: "",
            refs: steps.map((step, i) => ({
              path: step.path,
              scope: hunks[i].scope,
              hash: step.fingerprint,
              lines: { start: i, end: i },
              why: `w${i}`,
            })),
          },
        ],
      };
      const rewritten = hunks.map((hunk) =>
        tc.draw(gs.booleans()) ? { ...hunk, content: hunk.content + 10 } : hunk
      );
      const added = drawHunks(tc).map((hunk) => ({
        ...hunk,
        content: hunk.content + 20,
      }));
      const pushed = [...added, ...rewritten];
      const now = stepsOf(pushed);
      const walk = storyWalk(story, now, scopeIn(pushed), "h2");
      expectCovers(walk, now);
      const sharing = (hunk: Hunk) =>
        [...hunks, ...added].filter(
          (other) => other.path === hunk.path && other.scope === hunk.scope
        ).length;
      rewritten.forEach((hunk, i) => {
        const place = walk.byStep.get(now[added.length + i].id)!;
        const chapter = walk.chapters[place.chapter];
        if (hunk === hunks[i]) {
          // Same content: a why written for it (identical hunks are
          // interchangeable), wherever its lines now are.
          expect(chapter.kind).toBe("story");
          expect(place.entry.changed).toBe(false);
          const why = Number(place.entry.why!.slice(1));
          expect(steps[why].fingerprint).toBe(
            now[added.length + i].fingerprint
          );
        } else if (hunk.scope && sharing(hunk) === 1) {
          // New content in the one hunk of its declaration: its own place
          // and why, flagged.
          expect(chapter.kind).toBe("story");
          expect(place.entry).toMatchObject({ changed: true, why: `w${i}` });
        }
      });
      // New hunks wait in the app's chapter unless a rewritten hunk's ref
      // found them by their declaration.
      added.forEach((_, i) => {
        const place = walk.byStep.get(now[i].id)!;
        if (walk.chapters[place.chapter].kind === "story")
          expect(place.entry.changed).toBe(true);
        else expect(walk.chapters[place.chapter].title).toBe(NEW_SINCE_STORY);
      });
    },
    { testCases: 300 }
  ));

test("a draft keeps each named hunk once and the walk adds what it left out", () =>
  hegel.test(
    (tc) => {
      const hunks = drawHunks(tc);
      const steps = stepsOf(hunks);
      const scopeOf = scopeIn(hunks);
      const sent = storyHunks(steps, scopeOf);
      expect(new Set(sent.map((hunk) => hunk.id)).size).toBe(steps.length);
      const ids = [
        ...sent.map((hunk) => hunk.id),
        "h0",
        "x",
        `h${steps.length + 1}`,
      ];
      const draft = {
        explanation: " It does things. ",
        chapters: Array.from(
          { length: tc.draw(gs.integers({ minValue: 0, maxValue: 4 })) },
          (_, c) => ({
            title: `c${c}`,
            summary: "s",
            refs: Array.from(
              { length: tc.draw(gs.integers({ minValue: 0, maxValue: 5 })) },
              () => ({ hunk: tc.draw(gs.sampledFrom(ids)), why: "why" })
            ),
          })
        ),
      };
      const { story, dropped } = storyFromDraft(draft, steps, scopeOf, {
        pr: PR,
        base: "b",
        head: "h",
        model: "m",
      });
      const kept = story.chapters.flatMap((chapter) => chapter.refs);
      const named = draft.chapters.flatMap((chapter) => chapter.refs);
      const valid = new Set(
        named
          .map((ref) => ref.hunk)
          .filter((id) => sent.some((h) => h.id === id))
      );
      expect(kept.length).toBe(valid.size);
      expect(dropped).toBe(named.length - valid.size);
      expect(story.chapters.every((chapter) => chapter.refs.length > 0)).toBe(
        true
      );
      expect(story.explanation).toBe("It does things.");
      for (const ref of kept)
        expect(
          steps.some(
            (s) =>
              s.fingerprint === ref.hash &&
              s.path === ref.path &&
              scopeOf(s) === ref.scope
          )
        ).toBe(true);

      const walk = storyWalk(story, steps, scopeOf, "h");
      expectCovers(walk, steps);
      expect(walk.dropped).toBe(0);
      const placed = new Set(
        [...valid].map((id) => steps[Number(id.slice(1)) - 1].fingerprint)
      );
      const leftOut = steps.filter((step) => !placed.has(step.fingerprint));
      // Identical hunks are interchangeable: count by content.
      expect(walk.unplaced.length).toBe(steps.length - valid.size);
      for (const step of leftOut) expect(walk.byStep.has(step.id)).toBe(true);
      if (walk.unplaced.length)
        expect(walk.chapters.at(-1)?.title).toBe(NOT_IN_STORY);
    },
    { testCases: 300 }
  ));

test("an amendment adds hunks where it says and changes nothing else", () =>
  hegel.test(
    (tc) => {
      const hunks = drawHunks(tc);
      const steps = stepsOf(hunks);
      const scopeOf = scopeIn(hunks);
      const story = drawStory(tc, hunks);
      const before = storyWalk(story, steps, scopeOf, "head");
      const placing = before.unplaced;
      const ids = [...storyHunks(placing, scopeOf).map((h) => h.id), "nope"];
      const fresh = tc.draw(gs.integers({ minValue: 0, maxValue: 2 }));
      const amendment: ReviewStoryAmendment = {
        chapters: Array.from({ length: fresh }, (_, i) => ({
          title: `new${i}`,
          summary: "s",
        })),
        refs: Array.from(
          { length: tc.draw(gs.integers({ minValue: 0, maxValue: 6 })) },
          () => ({
            hunk: tc.draw(gs.sampledFrom(ids)),
            chapter: tc.draw(
              gs.integers({
                minValue: 0,
                maxValue: story.chapters.length + fresh,
              })
            ),
            why: "placed",
          })
        ),
      };
      const { story: amended, dropped } = amendStory(
        story,
        amendment,
        placing,
        scopeOf,
        { base: "b2", head: "head" }
      );
      expect(amended.head).toBe("head");
      expect(amended.base).toBe("b2");
      expect(amended.explanation).toBe(story.explanation);

      // Valid placements: a known hunk, first time, in a chapter that exists.
      const used = new Set<string>();
      const valid = amendment.refs.filter((ref) => {
        const ok =
          ref.hunk !== "nope" &&
          !used.has(ref.hunk) &&
          ref.chapter < story.chapters.length + fresh;
        if (ok) used.add(ref.hunk);
        return ok;
      });
      expect(dropped).toBe(amendment.refs.length - valid.length);
      story.chapters.forEach((chapter, c) => {
        const into = valid.filter((ref) => ref.chapter === c);
        const now = amended.chapters[c];
        if (!into.length) expect(now).toBe(chapter);
        expect(now.title).toBe(chapter.title);
        expect(now.summary).toBe(chapter.summary);
        expect(now.refs.slice(0, chapter.refs.length)).toEqual(chapter.refs);
        expect(now.refs.length - chapter.refs.length).toBe(into.length);
      });
      const freshUsed = amendment.chapters.filter((_, i) =>
        valid.some((ref) => ref.chapter === story.chapters.length + i)
      );
      expect(
        amended.chapters.slice(story.chapters.length).map((c) => c.title)
      ).toEqual(freshUsed.map((c) => c.title));

      const after = storyWalk(amended, steps, scopeOf, "head");
      expectCovers(after, steps);
      expect(after.unplaced.length).toBe(placing.length - valid.length);
      expect(parseReviewStory(JSON.stringify(amended))).toEqual(amended);
    },
    { testCases: 300 }
  ));

test("a kept story reads back as itself and anything else as none", () => {
  hegel.test(
    (tc) => {
      const story = drawStory(tc, drawHunks(tc));
      expect(parseReviewStory(JSON.stringify(story))).toEqual(story);
    },
    { testCases: 100 }
  );
  const story: ReviewStory = {
    version: 1,
    pr: PR,
    base: "b",
    head: "h",
    model: "m",
    explanation: "e",
    chapters: [
      {
        title: "t",
        summary: "s",
        refs: [{ path: "a", scope: "", hash: "x", lines: null, why: "w" }],
      },
    ],
  };
  for (const bad of [
    "{",
    "[]",
    "null",
    JSON.stringify({ ...story, version: 2 }),
    JSON.stringify({ ...story, pr: { owner: "o", repo: "r" } }),
    JSON.stringify({ ...story, chapters: [{ title: "t", summary: "s" }] }),
    JSON.stringify({
      ...story,
      chapters: [{ ...story.chapters[0], refs: [{ path: "a", why: "w" }] }],
    }),
    JSON.stringify({
      ...story,
      chapters: [
        {
          ...story.chapters[0],
          refs: [{ ...story.chapters[0].refs[0], lines: { start: "1" } }],
        },
      ],
    }),
  ])
    expect(parseReviewStory(bad)).toBeNull();
});

test("a hunk's declaration path is the innermost declaration holding its first change", () => {
  const segment = (keyword: string, name: string) => ({
    kind: "function" as never,
    keyword,
    name,
    old_line: 1,
    new_line: 1,
  });
  const symbols = {
    symbols: [
      {
        edits: [
          {
            path: "src/auth.rs",
            declaration: {
              scope: [segment("impl", "GhCliAuth")],
              subject: segment("fn", "resolve"),
              change: { kind: "modified" },
              parts: [
                {
                  kind: "changed",
                  old: { start: 8, end: 9 },
                  new: { start: 10, end: 12 },
                },
              ],
            },
          },
          {
            path: "src/auth.rs",
            declaration: {
              scope: [],
              subject: segment("impl", "GhCliAuth"),
              change: { kind: "modified" },
              parts: [{ kind: "added", new: { start: 2, end: 30 } }],
            },
          },
          {
            path: "src/auth.rs",
            declaration: {
              scope: [],
              subject: segment("fn", "removed_one"),
              change: {
                kind: "removed",
                old: { start: 40, end: 44 },
                head: 40,
              },
              parts: [],
            },
          },
        ],
      },
    ],
  } as unknown as ChangedSymbols;
  const scopeOf = declarationPaths(symbols);
  const at = (rows: { kind: "add" | "del"; line: number }[]) =>
    ({
      path: "src/auth.rs",
      rows: rows.map(({ kind, line }) => ({
        kind,
        text: "",
        oldLine: kind === "del" ? line : null,
        newLine: kind === "add" ? line : null,
        noNewline: false,
      })),
    }) as unknown as WalkStep;
  expect(scopeOf(at([{ kind: "add", line: 11 }]))).toBe(
    "impl GhCliAuth > fn resolve"
  );
  expect(scopeOf(at([{ kind: "add", line: 3 }]))).toBe("impl GhCliAuth");
  expect(scopeOf(at([{ kind: "del", line: 42 }]))).toBe("fn removed_one");
  expect(scopeOf(at([{ kind: "add", line: 99 }]))).toBe("");
  expect(
    scopeOf({ ...at([{ kind: "add", line: 11 }]), path: "other.rs" })
  ).toBe("");
  expect(declarationPaths(null)(at([{ kind: "add", line: 11 }]))).toBe("");
});
