import { useCallback, useLayoutEffect, useMemo, useRef, useState, type ComponentProps, type RefObject } from "react";
import type { BranchReviewDetail } from "../../bindings";
import { useFlowRegistry } from "../../components/MachineDiagram/flow";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { MarkdownContent } from "../../components/shared/MarkdownContent";
import { paneEntry } from "../../panes/paneAttributes";
import { Chapters } from "./Chapters";
import { chapterAtBeat, placeShowing, playable, type DiagramPlace, type PlayableDiagram } from "./diagrams";
import { HowItWorks } from "./HowItWorks";
import { useReadingFocus } from "./useReadingFocus";
import { useReviewMarks } from "./useReviewMarks";
import type { ReviewPlace } from "./useReviewPlace";
import { WhatToCheck } from "./WhatToCheck";
import "./explainer.css";

export interface ExplainerPlace {
  /** The page it is a place on: see `pageOf`. */
  page: string;
  /** The diagram on screen, and its beat. */
  shown: DiagramPlace;
  /** The chapters that diagram showed, and the code was on. */
  chapter: number | null;
  codeChapter: number | null;
  scrollTop: number;
}

interface ExplainerProps extends Pick<ComponentProps<typeof WhatToCheck>, "remote" | "placedOf" | "onChecks" | "onComment" | "onFinding"> {
  detail: BranchReviewDetail;
  reading: ReviewPlace;
  /** Position of the chapter the reader comes back from. */
  lastRead: number | null;
  /** Where the reader left this view, which it opens on again. */
  kept: RefObject<ExplainerPlace | null>;
  onOpen: (step: WalkStep) => void;
  onRead: () => void;
}

const NONE: readonly never[] = [];

/** Other diagrams are another page: none of its places hold. */
const pageOf = (diagrams: readonly PlayableDiagram[]) => diagrams.map(({ source }) => source).join("\n");

/** The chapter the code is on, read or not. */
const chapterOf = ({ story, current }: ReviewPlace) => (current && story?.byStep.get(current.id)?.chapter) ?? null;

/** The diagram as it was left, unless the reader went on to a chapter it does not show. */
function openingPlace(diagrams: readonly PlayableDiagram[], lastRead: number | null, codeChapter: number | null, left: ExplainerPlace | null): DiagramPlace {
  const isLeftThere = left && (left.codeChapter === codeChapter || left.chapter === lastRead);
  return isLeftThere ? left.shown : placeShowing(diagrams, lastRead);
}

/** Which diagram is on screen, from where it opened, and the beat it is on. */
function useShownDiagram(diagrams: readonly PlayableDiagram[], opening: () => DiagramPlace) {
  const [place, setPlace] = useState(opening);
  const [beat, setBeat] = useState(place.beat);
  const diagram = diagrams.at(place.at);

  return {
    place,
    beat,
    chapter: diagram ? chapterAtBeat(diagram, beat) : null,
    onBeat: useCallback((next: string | undefined) => { setBeat(next); }, []),
    choose: (at: number) => {
      setPlace({ at });
      setBeat(undefined);
    },
  };
}

/** Opens the page scrolled as it was left, and keeps its place when it goes. */
function useKeptPlace(page: RefObject<HTMLElement | null>, kept: RefObject<ExplainerPlace | null>, left: ExplainerPlace | null, now: Omit<ExplainerPlace, "scrollTop">) {
  const latest = useRef(now);
  latest.current = now;

  useLayoutEffect(() => {
    const element = page.current;
    if (!element) return;
    if (left) element.scrollTop = left.scrollTop;
    return () => { kept.current = { ...latest.current, scrollTop: element.scrollTop }; };
  }, [page, kept, left]);
}

function Page({ detail, reading, lastRead, kept, diagrams, onOpen, onRead, ...checks }: ExplainerProps & { diagrams: readonly PlayableDiagram[] }) {
  const page = useReadingFocus<HTMLDivElement>();
  const { story, findings, revision: { steps } } = reading;
  const { reviewed } = useReviewMarks(detail, steps);
  const id = pageOf(diagrams);
  const [left] = useState(() => (kept.current?.page === id ? kept.current : null));
  const codeChapter = chapterOf(reading);
  const { place, beat, chapter, onBeat, choose } = useShownDiagram(diagrams, () => openingPlace(diagrams, lastRead, codeChapter, left));
  useKeptPlace(page, kept, left, { page: id, shown: { at: place.at, beat }, chapter, codeChapter });
  // Fitting a stale story in comes first, where it can be done.
  const canFit = detail.story.stale !== null && detail.worktree !== null && detail.story.status.kind !== "writing";

  return (
    <div ref={page} tabIndex={-1} role="region" aria-label="Explainer" {...paneEntry} data-focus-halo="none" className="review-explainer">
      <div className="review-explainer-page">
        <section className="review-summary" aria-label="Summary">
          {story
            ? <MarkdownContent text={story.explanation} />
            : <p className="review-meta">The summary, diagrams and chapters appear here once the story is written.</p>}
        </section>
        <WhatToCheck {...checks} reviewId={detail.review.id} findings={findings} steps={steps} unverified={story?.unverified ?? NONE} />
        <Chapters
          chapters={story?.chapters ?? NONE}
          steps={steps}
          reviewed={reviewed}
          shown={chapter}
          isMain={!canFit}
          onOpen={onOpen}
          onRead={onRead}
        />
        <HowItWorks diagrams={diagrams} place={place} onChoose={choose} onBeat={onBeat} onOpen={onOpen} />
      </div>
    </div>
  );
}

/**
 * The view a review opens on, in the order a reviewer asks: what does it do,
 * what could be wrong, how does it work. The way into the code is beside it.
 */
export function Explainer(props: ExplainerProps) {
  const registry = useFlowRegistry();
  const told = props.reading.story?.diagrams ?? NONE;
  const diagrams = useMemo(() => playable(told, registry), [told, registry]);

  return <Page key={pageOf(diagrams)} {...props} diagrams={diagrams} />;
}
