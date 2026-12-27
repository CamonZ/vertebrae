import type {
  ChangedSymbols,
  DeclarationDiff,
  LineSpan,
  ReviewStoryAmendment,
  ReviewStoryDraft,
  ReviewStoryPr,
  ScopeSegment,
  StoryHunk,
} from "../../../../bindings";
import type { WalkOrder } from "../hunkWalk/useHunkWalk";
import { stepLines, type WalkStep } from "../hunkWalk/walkSteps";

/**
 * A PR's review story as kept: what the discussion model wrote, with each
 * hunk named so it can be found again after a push or a rebase.
 *
 * The model never decides what the reader sees. Its hunks are re-found in
 * the current comparison here (`storyWalk`), and every hunk is walked
 * exactly once whatever it returned.
 */
export interface ReviewStory {
  version: 1;
  pr: ReviewStoryPr;
  base: string;
  /** The PR head the story was written (or last amended) for. */
  head: string;
  model: string;
  explanation: string;
  chapters: StoryChapter[];
}

export interface StoryChapter {
  title: string;
  summary: string;
  refs: StoryRef[];
}

/** A hunk, named by what survives a push: its file, declaration and lines. */
export interface StoryRef {
  path: string;
  /** Its enclosing declarations (`impl GhCliAuth > fn resolve`); "" when none. */
  scope: string;
  /** Its changed lines' hash (the step's fingerprint). */
  hash: string;
  /** Its lines on the head; null for a hunk that only deletes. */
  lines: { start: number; end: number } | null;
  why: string;
}

/** A step's enclosing declarations; "" when unknown. */
export type ScopeOf = (step: WalkStep) => string;

export const NOT_IN_STORY = "Not in the story";
export const NEW_SINCE_STORY = "New since the story";

const segment = (s: ScopeSegment) => `${s.keyword} ${s.name}`.trim();

/** The spans an edit covers, by side. */
function editSpans(declaration: DeclarationDiff) {
  const old: LineSpan[] = [];
  const now: LineSpan[] = [];
  const take = (span: { old?: LineSpan | null; new?: LineSpan | null }) => {
    if (span.old) old.push(span.old);
    if (span.new) now.push(span.new);
  };
  if (declaration.change.kind !== "modified") take(declaration.change);
  for (const part of declaration.parts) take(part);
  return { old, now };
}

interface ChangedLine {
  side: "old" | "new";
  line: number;
}

interface Candidate {
  declaration: DeclarationDiff;
  spans: ReturnType<typeof editSpans>;
}

const within = (spans: readonly LineSpan[], line: number) =>
  spans.some((span) => span.start <= line && line <= span.end);

/**
 * Where each step is: the innermost changed declaration holding its first
 * changed line, else any of its changed lines, as `impl A > fn b`. "" for
 * code outside every declaration, or without symbols.
 */
export function declarationPaths(symbols: ChangedSymbols | null): ScopeOf {
  // Each file's named declarations with their changed spans, once.
  const byPath = new Map<string, Candidate[]>();
  for (const symbol of symbols?.symbols ?? [])
    for (const { path, declaration } of symbol.edits) {
      if (!declaration.subject && !declaration.scope.length) continue;
      const candidate = { declaration, spans: editSpans(declaration) };
      const known = byPath.get(path);
      if (known) known.push(candidate);
      else byPath.set(path, [candidate]);
    }
  return (step) => {
    const lines: ChangedLine[] = step.rows.flatMap((row): ChangedLine[] =>
      row.kind === "add" && row.newLine !== null
        ? [{ side: "new", line: row.newLine }]
        : row.kind === "del" && row.oldLine !== null
          ? [{ side: "old", line: row.oldLine }]
          : []
    );
    const candidates = byPath.get(step.path) ?? [];
    const holds = ({ spans }: Candidate, at: ChangedLine) =>
      within(at.side === "new" ? spans.now : spans.old, at.line);
    const deepest = (found: Candidate[]) =>
      found.reduce<Candidate | null>(
        (best, next) =>
          !best || next.declaration.scope.length > best.declaration.scope.length
            ? next
            : best,
        null
      );
    const first = lines[0];
    const best =
      (first && deepest(candidates.filter((c) => holds(c, first)))) ||
      deepest(candidates.filter((c) => lines.some((at) => holds(c, at))));
    if (!best) return "";
    const { scope, subject } = best.declaration;
    return [...scope, ...(subject ? [subject] : [])].map(segment).join(" > ");
  };
}

/** A step as a story names it, with its why. */
export function storyRef(step: WalkStep, scope: string, why: string): StoryRef {
  return {
    path: step.path,
    scope,
    hash: step.fingerprint,
    lines: stepLines(step, "new"),
    why,
  };
}

/** The steps as the model reads them, named `h1`, `h2`, … in order. */
export function storyHunks(
  steps: readonly WalkStep[],
  scopeOf: ScopeOf
): StoryHunk[] {
  return steps.map((step, i) => ({
    id: `h${String(i + 1)}`,
    walkId: step.id,
    path: step.path,
    scope: scopeOf(step),
    patch: step.rows
      .map(
        (row) =>
          `${row.kind === "add" ? "+" : row.kind === "del" ? "-" : " "}${row.text}`
      )
      .join("\n"),
  }));
}

/** The story a draft gives, and how many of its refs were dropped. */
export interface Drafted {
  story: ReviewStory;
  dropped: number;
}

/**
 * A draft of `steps` (named as `storyHunks` names them) as a story:
 * unknown and repeated hunk ids are dropped, and so are the chapters left
 * empty. Hunks the draft left out stay out: the walk puts them last.
 */
export function storyFromDraft(
  draft: ReviewStoryDraft,
  steps: readonly WalkStep[],
  scopeOf: ScopeOf,
  about: Pick<ReviewStory, "pr" | "base" | "head" | "model">
): Drafted {
  const byId = new Map(steps.map((step, i) => [`h${String(i + 1)}`, step]));
  const used = new Set<string>();
  let dropped = 0;
  const chapters = draft.chapters.flatMap((chapter): StoryChapter[] => {
    const refs = chapter.refs.flatMap((ref) => {
      const step = byId.get(ref.hunk);
      if (!step || used.has(ref.hunk)) {
        dropped++;
        return [];
      }
      used.add(ref.hunk);
      return [storyRef(step, scopeOf(step), ref.why.trim())];
    });
    return refs.length
      ? [{ title: chapter.title.trim(), summary: chapter.summary.trim(), refs }]
      : [];
  });
  return {
    story: {
      version: 1,
      ...about,
      explanation: draft.explanation.trim(),
      chapters,
    },
    dropped,
  };
}

/**
 * `story` with an amendment's hunks (`steps`, named as `storyHunks` names
 * them) added at the end of their chapters, and its new chapters after the
 * story's own, now for `head`. Nothing already in the story changes: its
 * chapters keep their titles, summaries and refs, the amended ones only
 * growing. Unknown or repeated hunks, and chapters that do not exist, are
 * dropped, and so are new chapters left empty.
 */
export function amendStory(
  story: ReviewStory,
  amendment: ReviewStoryAmendment,
  steps: readonly WalkStep[],
  scopeOf: ScopeOf,
  at: Pick<ReviewStory, "base" | "head">
): Drafted {
  const byId = new Map(steps.map((step, i) => [`h${String(i + 1)}`, step]));
  const added: StoryRef[][] = [
    ...story.chapters.map(() => []),
    ...amendment.chapters.map(() => []),
  ];
  const used = new Set<string>();
  let dropped = 0;
  for (const ref of amendment.refs) {
    const step = byId.get(ref.hunk);
    const into = added[ref.chapter];
    if (!step || !into || used.has(ref.hunk)) {
      dropped++;
      continue;
    }
    used.add(ref.hunk);
    into.push(storyRef(step, scopeOf(step), ref.why.trim()));
  }
  const own = story.chapters.map((chapter, i) =>
    added[i].length
      ? { ...chapter, refs: [...chapter.refs, ...added[i]] }
      : chapter
  );
  const fresh = amendment.chapters.flatMap((chapter, i) => {
    const refs = added[story.chapters.length + i];
    return refs.length
      ? [{ title: chapter.title.trim(), summary: chapter.summary.trim(), refs }]
      : [];
  });
  return {
    story: { ...story, ...at, chapters: [...own, ...fresh] },
    dropped,
  };
}

/** A step in a story's walk: its chapter and why. */
export interface StoryEntry {
  step: WalkStep;
  /** Null in the app's last chapter. */
  why: string | null;
  /** Found by its declaration: its code changed since the why was written. */
  changed: boolean;
}

export interface WalkChapter {
  title: string;
  /** The story's own (markdown), or the app's plain note on its chapter. */
  summary: string;
  /** Its number among the story's chapters as told; null for the app's. */
  number: number | null;
  /** The story's own, or the app's for the hunks the story does not place. */
  kind: "story" | "unplaced" | "new";
  entries: StoryEntry[];
}

/** Where a step is in a story's walk. */
export interface StoryPlace {
  chapter: number;
  /** Its position in the chapter, from 0. */
  position: number;
  entry: StoryEntry;
}

/** Chapters as a walk of their steps. */
export interface ChapterWalk {
  /** Every chapter with a step in it, in the story's order, the app's last. */
  chapters: WalkChapter[];
  byStep: ReadonlyMap<string, StoryPlace>;
  order: WalkOrder;
}

export interface StoryWalk extends ChapterWalk {
  explanation: string;
  /** The story's refs that name no current step (bad, repeated or gone). */
  dropped: number;
  /** The story without those refs (and the chapters they leave empty). */
  live: ReviewStory;
  /** Steps the app placed: what an amendment would place. */
  unplaced: WalkStep[];
}

/** `chapters` as walked: the empty ones left out, the story's numbered. */
export function chapterWalk(
  chapters: readonly Omit<WalkChapter, "number">[]
): ChapterWalk {
  let told = 0;
  const shown = chapters
    .filter((chapter) => chapter.entries.length)
    .map((chapter) => ({
      ...chapter,
      number: chapter.kind === "story" ? ++told : null,
    }));
  const byStep = new Map<string, StoryPlace>();
  shown.forEach((chapter, c) =>
    { chapter.entries.forEach((entry, position) =>
      byStep.set(entry.step.id, { chapter: c, position, entry })
    ); }
  );
  return {
    chapters: shown,
    byStep,
    order: {
      key: "story",
      steps: shown.flatMap((chapter) => chapter.entries.map((e) => e.step)),
      groupOf: (step) => String(byStep.get(step.id)?.chapter ?? -1),
    },
  };
}

/**
 * The story over the current steps. A ref finds the step with its hash
 * (in its declaration first, for identical hunks in different ones), else,
 * within its file, the step in its declaration (marked changed), the
 * story's refs in its order taking steps in source order, so an exact
 * match is never taken by a declaration's. A ref finding none is dropped. Every step left goes, in source order, in a last chapter: new
 * since the story when the head moved, else not in it.
 */
export function storyWalk(
  story: ReviewStory,
  steps: readonly WalkStep[],
  scopeOf: ScopeOf,
  head: string
): StoryWalk {
  const taken = new Map<number, { step: WalkStep; changed: boolean }>();
  const claimed = new Set<string>();
  const refs = story.chapters.flatMap((chapter) => chapter.refs);
  const claim = (
    index: number,
    find: (step: WalkStep) => boolean,
    changed: boolean
  ) => {
    const step = steps.find((step) => !claimed.has(step.id) && find(step));
    if (!step) return;
    claimed.add(step.id);
    taken.set(index, { step, changed });
  };
  const scopes = new Map<string, string>();
  const scope = (step: WalkStep) => {
    if (!scopes.has(step.id)) scopes.set(step.id, scopeOf(step));
    return scopes.get(step.id)!;
  };
  const exact = (ref: StoryRef) => (step: WalkStep) =>
    step.path === ref.path && step.fingerprint === ref.hash;
  // Identical hunks in different declarations: each ref's own first.
  refs.forEach((ref, i) =>
    { claim(i, (step) => exact(ref)(step) && scope(step) === ref.scope, false); }
  );
  refs.forEach((ref, i) => {
    if (!taken.has(i)) claim(i, exact(ref), false);
  });
  refs.forEach((ref, i) => {
    if (taken.has(i) || !ref.scope) return;
    claim(
      i,
      (step) => step.path === ref.path && scope(step) === ref.scope,
      true
    );
  });

  let next = 0;
  const chapters: Omit<WalkChapter, "number">[] = story.chapters.map((chapter) => ({
    title: chapter.title,
    summary: chapter.summary,
    kind: "story",
    entries: chapter.refs.flatMap((ref) => {
      const found = taken.get(next++);
      return found ? [{ ...found, why: ref.why }] : [];
    }),
  }));
  const unplaced = steps.filter((step) => !claimed.has(step.id));
  const moved = story.head !== head;
  chapters.push({
    title: moved ? NEW_SINCE_STORY : NOT_IN_STORY,
    summary: moved
      ? "These hunks are new since the story was written; update the story to place them."
      : "The story left these hunks out; the app added them here.",
    kind: moved ? "new" : "unplaced",
    entries: unplaced.map((step) => ({ step, why: null, changed: false })),
  });
  let at = 0;
  const live = {
    ...story,
    chapters: story.chapters.flatMap((chapter) => {
      const kept = chapter.refs.filter(() => taken.has(at++));
      return kept.length ? [{ ...chapter, refs: kept }] : [];
    }),
  };
  return {
    explanation: story.explanation,
    ...chapterWalk(chapters),
    dropped: refs.length - taken.size,
    live,
    unplaced,
  };
}

/** `count` and `one`, made plural past one: "1 hunk", "3 hunks". */
export const plural = (count: number, one: string) =>
  `${String(count)} ${count === 1 ? one : `${one}s`}`;

const isText = (value: unknown): value is string => typeof value === "string";
const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

function isLines(value: unknown): value is StoryRef["lines"] {
  return (
    value === null ||
    (isRecord(value) &&
      Number.isInteger(value.start) &&
      Number.isInteger(value.end))
  );
}

/** A kept story, or null for anything that is not one. */
export function parseReviewStory(text: string): ReviewStory | null {
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    return null;
  }
  if (
    !isRecord(value) ||
    value.version !== 1 ||
    !isRecord(value.pr) ||
    !isText(value.pr.owner) ||
    !isText(value.pr.repo) ||
    !Number.isInteger(value.pr.number) ||
    ![value.base, value.head, value.model, value.explanation].every(isText) ||
    !Array.isArray(value.chapters)
  )
    return null;
  const chapters = value.chapters.every(
    (chapter) =>
      isRecord(chapter) &&
      isText(chapter.title) &&
      isText(chapter.summary) &&
      Array.isArray(chapter.refs) &&
      chapter.refs.every(
        (ref) =>
          isRecord(ref) &&
          [ref.path, ref.scope, ref.hash, ref.why].every(isText) &&
          isLines(ref.lines)
      )
  );
  return chapters ? (value as unknown as ReviewStory) : null;
}
