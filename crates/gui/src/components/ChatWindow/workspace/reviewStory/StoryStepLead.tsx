import { MarkdownContent } from "../../../shared/MarkdownContent";
import type { WalkStep } from "../hunkWalk/walkSteps";
import type { ChapterWalk, WalkChapter } from "./reviewStory";

const CHANGED =
  "Changed since the story was written: the why may be out of date.";

function ChapterSummary({
  chapter,
}: {
  chapter: WalkChapter;
}) {
  if (chapter.kind !== "story") {
    return <p className="review-story-summary">{chapter.summary}</p>;
  }
  if (!chapter.summary) return null;
  return (
    <div className="review-story-summary review-story-prose">
      <MarkdownContent text={chapter.summary} />
    </div>
  );
}

/**
 * What the story says around the walk's step, above it: the change's
 * explanation (markdown, open on the walk's first step only), then the step's
 * chapter (numbered as the outline numbers it, with the step's place in
 * it; its summary open on the chapter's first step only).
 */
export function StoryStepLead({
  about,
  explanation,
  walk,
  step,
  first,
}: {
  /** What the explanation is of, as its heading. */
  about: string;
  explanation: string;
  walk: Pick<ChapterWalk, "chapters" | "byStep">;
  step: WalkStep;
  /** The walk's first step. */
  first: boolean;
}) {
  const place = walk.byStep.get(step.id);
  const chapter = place ? walk.chapters.at(place.chapter) : undefined;
  if (!place || !chapter) return null;
  const { position } = place;
  const told = walk.chapters.filter((c) => c.number).length;
  const where = chapter.number ? `Chapter ${String(chapter.number)} of ${String(told)}` : null;
  const opening = position === 0;
  return (
    <div className="review-story-lead">
      {explanation && (
        // Remounted on leaving the first step, so it closes there.
        <details
          key={first ? "first" : "rest"}
          className="review-story-about"
          open={first || undefined}
        >
          <summary>{about}</summary>
          <div className="review-story-prose">
            <MarkdownContent text={explanation} />
          </div>
        </details>
      )}
      <details
        // Remounted per chapter and on leaving its first step: the summary
        // opens as the chapter starts, then stays out of the way.
        key={`${String(place.chapter)}:${opening}`}
        className="review-story-chapter"
        data-kind={chapter.kind}
        open={opening || undefined}
      >
        <summary>
          {where && <span className="review-story-where">{where}</span>}
          <span className="review-story-chapter-title">{chapter.title}</span>
          <span className="review-story-where review-story-place">
            hunk {position + 1} of {chapter.entries.length}
          </span>
        </summary>
        <ChapterSummary chapter={chapter} />
      </details>
    </div>
  );
}

/**
 * Why the story has the step here (markdown), under its position: tagged
 * when its code changed since the why was written.
 */
export function StoryStepWhy({
  walk,
  step,
}: {
  walk: Pick<ChapterWalk, "chapters" | "byStep">;
  step: WalkStep;
}) {
  const entry = walk.byStep.get(step.id)?.entry;
  if (!entry?.why && !entry?.changed) return null;
  return (
    <div className="review-story-why review-story-prose">
      {entry.changed && (
        <span className="review-story-changed" title={CHANGED}>
          Changed since written
        </span>
      )}
      {entry.why && <MarkdownContent text={entry.why} />}
    </div>
  );
}
