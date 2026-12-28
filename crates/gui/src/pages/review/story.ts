import type { ChangeChunk, ReviewStory } from "../../bindings";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import {
  chapterWalk,
  NEW_SINCE_STORY,
  NOT_IN_STORY,
  type ChapterWalk,
} from "../../components/ChatWindow/workspace/reviewStory/reviewStory";

/** A review's story over the steps it is read by. */
export interface ToldStory extends ChapterWalk {
  explanation: string;
  /** What the writer says nobody has shown to work. */
  unverified: readonly string[];
  diagrams: readonly ToldDiagram[];
}

/** A diagram and what it leads to; a link that leads nowhere is not in it. */
export interface ToldDiagram {
  title: string;
  /** A flow spec, valid or not. */
  source: string;
  /** Position in `chapters` of the one it shows. */
  chapter: number | null;
  /** Beats that show another chapter. */
  beats: ReadonlyMap<string, number>;
  /** The step each part stands for. */
  parts: ReadonlyMap<string, WalkStep>;
}

/** Where in `steps` each of `chunks` is; undefined when it is not there. */
function stepsOf(chunks: readonly ChangeChunk[], steps: readonly WalkStep[]) {
  const name = (of: ChangeChunk | WalkStep) => `${of.path}\n${of.fingerprint}`;
  const alike = new Map<string, WalkStep[]>();
  for (const step of steps) {
    const known = alike.get(name(step));
    if (known) known.push(step);
    else alike.set(name(step), [step]);
  }
  return chunks.map((chunk) => alike.get(name(chunk))?.shift());
}

/**
 * The story as the daemon placed it over `chunks`, on the steps this page
 * cut from the same revision. Every step is in it once, whatever it says.
 */
export function toldStory(
  { explanation, unverified, placement }: ReviewStory,
  chunks: readonly ChangeChunk[],
  steps: readonly WalkStep[]
): ToldStory {
  const at = stepsOf(chunks, steps);
  const unplaced = new Set(steps);
  const take = (chunk: number) => {
    const step = at.at(chunk);
    return step && unplaced.delete(step) ? step : null;
  };
  const chapters = placement.chapters.map(({ title, summary, chunks }) => ({
    title,
    summary,
    kind: "story" as const,
    entries: chunks.flatMap(({ chunk, why, changed }) => {
      const step = take(chunk);
      return step ? [{ step, why, changed }] : [];
    }),
  }));
  const leftOut = placement.left_out.flatMap((chunk) => take(chunk) ?? []);
  const untold = (step: WalkStep) => ({ step, why: null, changed: false });

  const walk = chapterWalk([
    ...chapters,
    {
      title: NEW_SINCE_STORY,
      summary: "These chunks are new since the story was written. Update the story to give each its place.",
      kind: "new",
      entries: [...unplaced].map(untold),
    },
    {
      title: NOT_IN_STORY,
      summary: "The story leaves these chunks out.",
      kind: "unplaced",
      entries: leftOut.map(untold),
    },
  ]);
  /** Where a placed chapter is in the walk, which has none without a step. */
  const chapterAt = (placed: number | null) => {
    const first = placed === null ? undefined : chapters.at(placed)?.entries.at(0);
    return (first && walk.byStep.get(first.step.id)?.chapter) ?? null;
  };

  return {
    explanation,
    unverified,
    diagrams: placement.diagrams.map(({ title, source, shows, parts }) => ({
      title,
      source,
      chapter: chapterAt(shows.chapter),
      beats: new Map(shows.beats.flatMap(({ beat, chapter }) => {
        const shown = chapterAt(chapter);
        return shown === null ? [] : [[beat, shown] as const];
      })),
      parts: new Map(parts.flatMap(({ part, code }) => {
        const step = at.at(code);
        return step ? [[part, step] as const] : [];
      })),
    })),
    ...walk,
  };
}
