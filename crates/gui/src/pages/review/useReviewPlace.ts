import { useCallback, useEffect, useRef, useState } from "react";
import type { PlacedFinding } from "../../bindings";
import type { JumpTarget } from "../../components/ChatWindow/workspace/AllChangesView";
import {
  stepAt,
  stepStart,
  type WalkPlace,
  type WalkStep,
} from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import type { ViewportAnchor } from "../../components/ChatWindow/workspace/viewportAnchor";
import { discussionsOf } from "./discussionSessions";
import { lineAfterMove, stepAfterMove } from "./reviewPlace";
import type { Revision } from "./revision";
import type { ToldStory } from "./story";

/** A revision, its story once it has one, and what was found on it. */
export interface Subject {
  revision: Revision;
  story: ToldStory | null;
  findings: readonly PlacedFinding[];
}

export type Order = "story" | "file";

interface Reading extends Subject {
  /** The order chosen; without a story it is by file whatever this says. */
  order: Order;
  /** The chunk being read; null is the order's first. */
  place: WalkPlace | null;
  /** Where the diff was last told to scroll. */
  jump: JumpTarget | null;
  /** The reader went to a chunk or a comment, or chose an order. */
  moved: boolean;
}

const inOrder = ({ revision, story, order }: Reading) =>
  (order === "story" && story?.order.steps) || revision.steps;

function currentStep(reading: Reading): WalkStep | undefined {
  const { revision: { steps }, place } = reading;
  return place ? steps.at(stepAt(steps, place)) : inOrder(reading).at(0);
}

/** The current chunk held by its place, so that another order keeps it. */
const inPlace = (reading: Reading): Reading => ({
  ...reading,
  place: currentStep(reading)?.anchor ?? null,
});

/** From the top: of the story when there is one. */
function opened(subject: Subject, nonce: number): Reading {
  const first = subject.story?.order.steps.at(0);
  const isAtTop = !first || first === subject.revision.steps.at(0);

  return {
    ...subject,
    order: subject.story ? "story" : "file",
    place: null,
    jump: isAtTop ? null : { ...stepStart(first), nonce, keep: true },
    moved: false,
  };
}

/** The findings can change alone; nothing moves then. */
const withFindings = (shown: Reading, { findings }: Subject): Reading =>
  shown.findings === findings ? shown : { ...shown, findings };

/** Lines are picked to ask about, or a discussion is open. */
function isAsking(reviewId: string) {
  const { selection, activeId } = discussionsOf(reviewId).getSnapshot();
  return selection !== null || activeId !== null;
}

/** Nobody has read on from where the page opened, scrolling included. */
function isUntouched(shown: Reading, seen: ViewportAnchor | null) {
  const { steps } = shown.revision;
  return (
    !shown.moved && (!seen || steps.at(stepAt(steps, seen)) === currentStep(shown))
  );
}

function carriedOver(
  shown: Reading,
  latest: Subject,
  seen: ViewportAnchor | null,
  nonce: number
): Reading {
  const isFirstStory = !shown.story && latest.story !== null;
  if (isFirstStory && isUntouched(shown, seen)) return opened(latest, nonce);

  const pinned = { ...inPlace(shown), ...latest };
  if (shown.revision === latest.revision) return pinned;
  return { ...pinned, ...onNewCode(shown, latest, seen, nonce) };
}

/** Where the reader's chunk, and line, went in another revision. */
function onNewCode(
  shown: Reading,
  latest: Subject,
  seen: ViewportAnchor | null,
  nonce: number
): Pick<Reading, "place" | "jump"> {
  const before = shown.revision.steps;
  const after = latest.revision.steps;
  const step = currentStep(shown);
  const to = step ? stepAfterMove(before, step, after) : null;
  if (!to) return { place: null, jump: null };

  // With the code off the page, its line is where it was last told to scroll.
  const line = seen ?? shown.jump;
  const top = (line && lineAfterMove(before, line, after)) ?? stepStart(to);
  return { place: to.anchor, jump: { ...top, nonce, keep: true } };
}

export type ReviewPlace = ReturnType<typeof useReviewPlace>;

/**
 * Where the reader is in a review. A new revision or story takes the shown
 * one's place in one step, with the reader still on the chunk, and the line,
 * they were on. The first story is the exception: a reader who has not read
 * on yet, or asked anything, starts at its first chunk.
 */
export function useReviewPlace(reviewId: string, latest: Subject) {
  const [reading, setReading] = useState<Reading>(() => opened(latest, 0));
  /** Reads the diff's first line in view. */
  const viewport = useRef<(() => ViewportAnchor | null) | null>(null);
  const nonce = useRef(0);

  useEffect(() => {
    // Read while the old revision is still drawn.
    const seen = viewport.current?.() ?? null;
    const next = ++nonce.current;
    const asking = isAsking(reviewId);
    setReading((shown) =>
      shown.revision === latest.revision && shown.story === latest.story
        ? withFindings(shown, latest)
        : carriedOver(
            { ...shown, moved: shown.moved || asking },
            latest,
            seen,
            next
          )
    );
  }, [latest, reviewId]);

  /** Goes to a step's start, or to `line` in it. */
  const goTo = (step: WalkStep, line?: WalkPlace) => {
    const jump: JumpTarget = {
      ...(line ?? { ...stepStart(step), keep: true }),
      nonce: ++nonce.current,
      smooth: true,
    };
    setReading((shown) => ({ ...shown, place: step.anchor, jump, moved: true }));
  };
  /** The current chunk stays, and in view: what the story says takes room. */
  const setOrder = (order: Order) => {
    const next = ++nonce.current;
    setReading((shown) => {
      const step = currentStep(shown);
      const jump = step && { ...stepStart(step), nonce: next, keep: true as const };
      return { ...inPlace(shown), order, jump: jump ?? null, moved: true };
    });
  };

  /** Show a place in the diff that is no chunk's start, such as a comment. */
  const show = (at: Omit<JumpTarget, "nonce">) => {
    const jump = { ...at, nonce: ++nonce.current };
    setReading((shown) => ({ ...shown, jump, moved: true }));
  };

  /** The code is about to leave the page: it opens again on the line in view. */
  const keepLine = useCallback(() => {
    const seen = viewport.current?.() ?? null;
    if (!seen) return;
    const jump = { ...seen, nonce: ++nonce.current, keep: true as const };
    setReading((shown) => ({
      ...shown,
      jump,
      moved: !isUntouched(shown, seen),
    }));
  }, []);

  return { ...reading, current: currentStep(reading), viewport, goTo, show, setOrder, keepLine };
}
