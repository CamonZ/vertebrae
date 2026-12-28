import { useCallback, useLayoutEffect, useMemo, useRef, useState, type ComponentProps, type RefObject } from "react";
import type { BranchReviewDetail } from "../../bindings";
import { useFlowRegistry } from "../../components/MachineDiagram/flow";
import { Button } from "../../components/atoms/Button";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { MarkdownContent } from "../../components/shared/MarkdownContent";
import { paneEntry } from "../../panes/paneAttributes";
import { Chapters } from "./Chapters";
import { chapterAtBeat, placeShowing, playable, type DiagramPlace, type PlayableDiagram } from "./diagrams";
import { HeldPlace } from "./HeldPlace";
import { HowItWorks } from "./HowItWorks";
import { canBeWritten } from "./storyActions";
import { ChangeSizes, Commits, KnownSummary } from "./Untold";
import { useReadingFocus } from "./useReadingFocus";
import { useReviewIntent } from "./useReviewIntent";
import { useReviewMarks } from "./useReviewMarks";
import type { ReviewPlace } from "./useReviewPlace";
import type { StoryWriting } from "./useStoryWriting";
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
  writing: StoryWriting;
  /** Position of the chapter the reader comes back from. */
  lastRead: number | null;
  /** Where the reader left this view, which it opens on again. */
  kept: RefObject<ExplainerPlace | null>;
  onOpen: (step: WalkStep) => void;
  onRead: () => void;
}

const NONE: readonly never[] = [];

/** A story, or other diagrams, make another page: no place on the last one holds. */
const pageOf = (story: ReviewPlace["story"], diagrams: readonly PlayableDiagram[]) =>
  [story ? "told" : "untold", ...diagrams.map(({ source }) => source)].join("\n");

/** The chapter the code is on, read or not. */
const chapterOf = ({ story, current }: ReviewPlace) => (current && story?.byStep.get(current.id)?.chapter) ?? null;

/** The diagram as it was left, unless the reader went on to a chapter it does not show. */
function openingPlace(diagrams: readonly PlayableDiagram[], lastRead: number | null, codeChapter: number | null, left: ExplainerPlace | null): DiagramPlace {
  const isLeftThere = left && (left.codeChapter === codeChapter || left.chapter === lastRead);
  return isLeftThere ? left.shown : placeShowing(diagrams, lastRead);
}

/** Which diagram is on screen, from where it opened, and the beat it is on. Another page opens anew. */
function useShownDiagram(page: string, diagrams: readonly PlayableDiagram[], opening: () => DiagramPlace) {
  const open = () => {
    const place = opening();
    return { page, place, beat: place.beat };
  };
  const [kept, setKept] = useState(open);
  let shown = kept;
  if (kept.page !== page) {
    shown = open();
    setKept(shown);
  }
  const { place, beat } = shown;
  const diagram = diagrams.at(place.at);

  return {
    place,
    beat,
    chapter: diagram ? chapterAtBeat(diagram, beat) : null,
    onBeat: useCallback((next: string | undefined) => { setKept((last) => ({ ...last, beat: next })); }, []),
    choose: (at: number) => { setKept({ page, place: { at }, beat: undefined }); },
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

/** The way to the review's first story, or what it is missing. */
function askForStory(detail: BranchReviewDetail, writing: StoryWriting, branchMissing: boolean | undefined) {
  // While it is written, or once that failed, the notice above has the way on.
  if (detail.story.status.kind !== "none" || detail.review.revision.chunk_count === 0) return null;
  if (!canBeWritten(detail)) {
    // A merged branch is often deleted: then there is nothing to check out.
    if (detail.review.merged && branchMissing !== false) return null;
    return <p className="review-meta">Writing a story needs the branch checked out.</p>;
  }

  return (
    <Button
      size="sm"
      variant="secondary"
      title="A model reads the changes and writes a summary, diagrams and chapters."
      disabled={writing.isStarting}
      onClick={() => { writing.start("rewrite"); }}
    >
      Write story
    </Button>
  );
}

interface SummaryProps extends Pick<ExplainerProps, "detail" | "writing" | "remote"> {
  reading: ReviewPlace;
  /** The reader is past the summary: only it gives way to a story, and the rest they read stays. */
  hasReadOn: boolean;
}

/** What the story says the change does, or what is known without one. */
function Summary({ detail, writing, remote, reading, hasReadOn }: SummaryProps) {
  const { story, revision: { outline } } = reading;
  const intent = useReviewIntent(detail.review, remote, story === null);

  return (
    <>
      {story
        ? <section className="review-summary" aria-label="Summary"><MarkdownContent text={story.explanation} /></section>
        : <KnownSummary intent={intent} commits={outline.commits} action={askForStory(detail, writing, remote.branchMissing)} />}
      {(!story || hasReadOn) && (
        <>
          <ChangeSizes outline={outline} />
          {intent && intent.kind !== "commits" && <Commits outline={outline} />}
        </>
      )}
    </>
  );
}

/** Fitting a stale story in comes before the way into the code, where it can be done. */
const canFit = ({ story, worktree }: BranchReviewDetail) => story.stale !== null && worktree !== null && story.status.kind !== "writing";

/**
 * The view a review opens on, in the order a reviewer asks: what does it do,
 * what could be wrong, how does it work. The way into the code is beside it.
 * Until there is a story, what is known without one takes its place.
 */
export function Explainer({ detail, reading, writing, lastRead, kept, onOpen, onRead, ...checks }: ExplainerProps) {
  const { story, findings, revision: { steps } } = reading;
  const registry = useFlowRegistry();
  const told = story?.diagrams ?? NONE;
  const diagrams = useMemo(() => playable(told, registry), [told, registry]);
  const page = useReadingFocus<HTMLDivElement>();
  const { reviewed } = useReviewMarks(detail, steps);

  const id = pageOf(story, diagrams);
  const [left] = useState(() => (kept.current?.page === id ? kept.current : null));
  const codeChapter = chapterOf(reading);
  const { place, beat, chapter, onBeat, choose } = useShownDiagram(id, diagrams, () =>
    openingPlace(diagrams, lastRead, codeChapter, left?.page === id ? left : null));
  useKeptPlace(page, kept, left, { page: id, shown: { at: place.at, beat }, chapter, codeChapter });

  const [hasReadOn, setHasReadOn] = useState(false);

  return (
    <div
      ref={page}
      tabIndex={-1}
      role="region"
      aria-label="Explainer"
      {...paneEntry}
      data-focus-halo="none"
      className="review-explainer"
      onScroll={({ currentTarget }) => { if (!story) setHasReadOn(currentTarget.scrollTop > 0); }}
    >
      <HeldPlace scroller={page}>
        <div className="review-explainer-page">
          <div className="review-explainer-main">
            <Summary detail={detail} writing={writing} remote={checks.remote} reading={reading} hasReadOn={hasReadOn} />
            <WhatToCheck {...checks} reviewId={detail.review.id} findings={findings} steps={steps} unverified={story?.unverified ?? NONE} />
          </div>
          {steps.length > 0 && (
            <Chapters
              chapters={story?.chapters ?? NONE}
              steps={steps}
              reviewed={reviewed}
              shown={chapter}
              isMain={!canFit(detail)}
              onOpen={onOpen}
              onRead={onRead}
            />
          )}
          <HowItWorks key={id} diagrams={diagrams} place={place} onChoose={choose} onBeat={onBeat} onOpen={onOpen} />
        </div>
      </HeldPlace>
    </div>
  );
}
