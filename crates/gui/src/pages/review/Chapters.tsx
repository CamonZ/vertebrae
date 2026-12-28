import { useEffect, useRef } from "react";
import { Button } from "../../components/atoms/Button";
import type { WalkChapter } from "../../components/ChatWindow/workspace/reviewStory/reviewStory";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";

function Chapter({ chapter: { title, summary, number, entries }, reviewed, isShown, onOpen }: {
  chapter: WalkChapter;
  reviewed: ReadonlySet<string>;
  isShown: boolean;
  onOpen: (step: WalkStep) => void;
}) {
  const unread = entries.filter(({ step }) => !reviewed.has(step.id));
  const next = unread.at(0) ?? entries.at(0);

  return (
    <li>
      <button
        type="button"
        aria-current={isShown ? "step" : undefined}
        title={summary.replace(/`/g, "") || undefined}
        onClick={() => { if (next) onOpen(next.step); }}
      >
        <span className="review-number">{number ?? "·"}</span>
        <span>{title}</span>
        <span className="review-number">{entries.length - unread.length}/{entries.length}</span>
      </button>
    </li>
  );
}

/** Keeps the marked chapter in view in a list too long to show whole. */
function useMarkInView(shown: number | null) {
  const list = useRef<HTMLOListElement>(null);

  useEffect(() => {
    const ol = list.current;
    const chapter = shown === null ? undefined : ol?.children.item(shown);
    if (!ol || !(chapter instanceof HTMLElement)) return;
    const { offsetTop: top, offsetHeight: height } = chapter;
    // Not `scrollIntoView`, which would move the page from the diagram too.
    if (top < ol.scrollTop) ol.scrollTop = top;
    else if (top + height > ol.scrollTop + ol.clientHeight) ol.scrollTop = top + height - ol.clientHeight;
  }, [shown]);

  return list;
}

/** The way into the code: the story's chapters if there is one, and how much is read. */
export function Chapters({ chapters, steps, reviewed, shown, isMain, onOpen, onRead }: {
  chapters: readonly WalkChapter[];
  steps: readonly WalkStep[];
  reviewed: ReadonlySet<string>;
  /** Position of the one the diagram shows. */
  shown: number | null;
  /** Whether reading is the page's one main action. */
  isMain: boolean;
  onOpen: (step: WalkStep) => void;
  onRead: () => void;
}) {
  const list = useMarkInView(shown);
  const title = chapters.length > 0 ? "Chapters" : "Changes";

  return (
    <aside className="review-chapters" data-held="last" aria-label={title}>
      <div>
        <header>
          <h2>{title}</h2>
          <span className="review-number">{reviewed.size}/{steps.length} reviewed</span>
        </header>
        {chapters.length > 0 && (
          <ol ref={list} role="list">
            {chapters.map((chapter, at) => (
              <Chapter key={at} chapter={chapter} reviewed={reviewed} isShown={at === shown} onOpen={onOpen} />
            ))}
          </ol>
        )}
        <Button size="sm" variant={isMain ? "primary" : "secondary"} onClick={onRead}>Read the changes</Button>
      </div>
    </aside>
  );
}
