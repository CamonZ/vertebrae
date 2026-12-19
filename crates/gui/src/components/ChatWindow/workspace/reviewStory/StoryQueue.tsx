import { useEffect, useRef, type Ref } from "react";
import { stepRange } from "../hunkWalk/walkSteps";
import type { HunkWalk } from "../hunkWalk/useHunkWalk";
import type { StoryEntry, WalkChapter } from "./reviewStory";
import "./reviewStory.css";

type QueueWalk = Pick<HunkWalk, "step" | "reviewed" | "goToStep">;

/** A chapter's entries in runs of one file, as they are told. */
function fileRuns(entries: readonly StoryEntry[]) {
  const runs: { path: string; entries: StoryEntry[] }[] = [];
  for (const entry of entries) {
    const last = runs.at(-1);
    if (last?.path === entry.step.path) last.entries.push(entry);
    else runs.push({ path: entry.step.path, entries: [entry] });
  }
  return runs;
}

/** Markdown as one line of text, for a label or tooltip. */
const plain = (markdown: string) =>
  markdown
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/[*`]+|^\s*(#+|>|[-+]|\d+\.)\s+/gm, "")
    .replace(/\s+/g, " ")
    .trim();

/**
 * Each path by its file name, or with as many folders as tell it apart
 * from the other paths of the same name.
 */
const tail = (path: string, parts: number) =>
  path.split("/").slice(-parts).join("/");

function shortNames(paths: readonly string[]) {
  const unique = [...new Set(paths)];
  const names = new Map<string, string>();
  for (const path of unique) {
    const parts = path.split("/");
    let take = 1;
    while (
      take < parts.length &&
      unique.some(
        (other) => other !== path && tail(other, take) === tail(path, take)
      )
    )
      take++;
    names.set(path, tail(path, take));
  }
  return names;
}

/**
 * The walk's queue in the story's order, in two parts. Above, the story's
 * outline, always in view: each chapter (numbered as told, the app's own
 * last and unnumbered) with how many of its hunks are reviewed, the
 * current one marked. Below, the current chapter's hunks under their
 * files, each by its why (its range when the story gave none). A chapter
 * goes to its first hunk not yet reviewed; a hunk goes to itself. The
 * current chapter and hunk are kept in view as the walk moves. The
 * current hunk is the queue's one tab stop; ↑/↓ between its rows is
 * handled by Changes' key handler, as in the file list.
 */
export function StoryQueue({
  listRef,
  chapters,
  walk,
}: {
  /** The sidebar list Changes' key handler moves ↑/↓ in. */
  listRef: Ref<HTMLElement>;
  chapters: readonly WalkChapter[];
  walk: QueueWalk;
}) {
  const here = chapters.findIndex((chapter) =>
    chapter.entries.some((entry) => entry.step.id === walk.step?.id)
  );
  const doneIn = (chapter: WalkChapter) =>
    chapter.entries.filter((entry) => walk.reviewed.has(entry.step.id)).length;
  const total = chapters.reduce((sum, c) => sum + c.entries.length, 0);
  const reviewed = chapters.reduce((sum, c) => sum + doneIn(c), 0);
  const named = chapters.map((chapter) => ({
    chapter,
    number: chapter.number,
    name: chapter.number
      ? `${String(chapter.number)} · ${chapter.title}`
      : chapter.title,
  }));
  const open = named[here];
  const outline = useRef<HTMLOListElement>(null);
  const hunks = useRef<HTMLOListElement>(null);
  useEffect(() => {
    outline.current
      ?.querySelector('[aria-current="true"]')
      ?.scrollIntoView?.({ block: "nearest" });
  }, [here]);
  const current = walk.step?.id;
  useEffect(() => {
    hunks.current
      ?.querySelector('[aria-current="step"]')
      ?.scrollIntoView?.({ block: "nearest" });
  }, [current]);
  const names = shortNames(
    open?.chapter.entries.map((entry) => entry.step.path) ?? []
  );
  return (
    <nav
      ref={listRef}
      tabIndex={-1}
      aria-label="Story queue"
      aria-keyshortcuts="ArrowUp ArrowDown"
      className="story-queue-panel"
    >
      <section aria-label="Chapters" className="story-queue-outline">
        <p className="story-queue-summary">
          <span>Story</span>
          <span className="story-queue-count">
            {reviewed}/{total} reviewed
          </span>
        </p>
        <ol ref={outline} aria-label="Story" className="story-queue">
          {named.map(({ chapter, number, name }, c) => {
            const done = doneIn(chapter);
            const next =
              chapter.entries.find(
                (entry) => !walk.reviewed.has(entry.step.id)
              ) ?? chapter.entries[0];
            return (
              <li key={`${String(c)}:${chapter.title}`} data-kind={chapter.kind}>
                <button
                  type="button"
                  className="story-queue-chapter"
                  tabIndex={here === -1 && c === 0 ? 0 : -1}
                  aria-current={c === here ? "true" : undefined}
                  aria-label={`${name}, ${String(done)} of ${String(chapter.entries.length)} reviewed`}
                  title={plain(chapter.summary) || chapter.title}
                  onClick={() => { if (next) walk.goToStep(next.step); }}
                >
                  <span className="story-queue-number">{number ?? "·"}</span>
                  <span className="story-queue-name">{chapter.title}</span>
                  <span className="story-queue-count">
                    {done}/{chapter.entries.length}
                  </span>
                </button>
              </li>
            );
          })}
        </ol>
      </section>
      {open && (
        <ol ref={hunks} aria-label={open.name} className="story-queue-files">
          {fileRuns(open.chapter.entries).map((run, r) => (
            <li key={`${String(r)}:${run.path}`}>
              <p className="story-queue-file" title={run.path}>
                {names.get(run.path)}
              </p>
              <ol
                aria-label={`${names.get(run.path)} in ${open.name}`}
                className="story-queue-hunks"
              >
                {run.entries.map(({ step, why }) => (
                  <li key={step.id}>
                    <button
                      type="button"
                      className="story-queue-hunk"
                      tabIndex={step.id === walk.step?.id ? 0 : -1}
                      aria-current={
                        step.id === walk.step?.id ? "step" : undefined
                      }
                      title={why ? `${step.path}\n${plain(why)}` : step.path}
                      onClick={() => { walk.goToStep(step); }}
                    >
                      <span className="hunk-walk-queue-mark">
                        {walk.reviewed.has(step.id) && (
                          <>
                            <span aria-hidden>✓</span>
                            <span className="sr-only">Reviewed</span>
                          </>
                        )}
                      </span>
                      {why ? (
                        <span className="story-queue-why">{plain(why)}</span>
                      ) : (
                        <span className="story-queue-range">
                          {stepRange(step) ?? "Whole file"}
                        </span>
                      )}
                    </button>
                  </li>
                ))}
              </ol>
            </li>
          ))}
        </ol>
      )}
    </nav>
  );
}
