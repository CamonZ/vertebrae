import { useEffect, useRef, useState } from "react";
import type { JumpTarget } from "../../components/ChatWindow/workspace/AllChangesView";
import {
  stepAt,
  stepStart,
  type WalkPlace,
  type WalkStep,
} from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import type { ViewportAnchor } from "../../components/ChatWindow/workspace/viewportAnchor";
import { lineAfterMove, stepAfterMove } from "./reviewPlace";
import type { Revision } from "./revision";

interface Reading {
  revision: Revision;
  /** The chunk being read; null is the first. */
  place: WalkPlace | null;
  /** Where the diff was last told to scroll. */
  jump: JumpTarget | null;
}

function carriedOver(
  { revision: { steps: before }, place }: Reading,
  revision: Revision,
  seen: ViewportAnchor | null,
  nonce: number
): Reading {
  const after = revision.steps;
  const step = before.at(place ? stepAt(before, place) : 0);
  const next = step ? stepAfterMove(before, step, after) : null;
  if (!next) return { revision, place: null, jump: null };

  const top = (seen && lineAfterMove(before, seen, after)) ?? stepStart(next);
  return {
    revision,
    place: next.anchor,
    jump: { ...top, nonce, keep: true },
  };
}

export type ReviewPlace = ReturnType<typeof useReviewPlace>;

/**
 * Where the reader is in a review. A new revision takes the shown one's
 * place in one step, with the reader still on the chunk, and the line, they
 * were on.
 */
export function useReviewPlace(latest: Revision) {
  const [reading, setReading] = useState<Reading>({
    revision: latest,
    place: null,
    jump: null,
  });
  /** Reads the diff's first line in view. */
  const viewport = useRef<(() => ViewportAnchor | null) | null>(null);
  const nonce = useRef(0);

  useEffect(() => {
    // Read while the old revision is still drawn.
    const seen = viewport.current?.() ?? null;
    const next = ++nonce.current;
    setReading((shown) =>
      shown.revision === latest ? shown : carriedOver(shown, latest, seen, next)
    );
  }, [latest]);

  /** Goes to a step's start, or to `line` in it. */
  const goTo = (step: WalkStep, line?: WalkPlace) => {
    const jump: JumpTarget = {
      ...(line ?? { ...stepStart(step), keep: true }),
      nonce: ++nonce.current,
      smooth: true,
    };
    setReading((shown) => ({ ...shown, place: step.anchor, jump }));
  };

  /** Show a place in the diff that is no chunk's start, such as a comment. */
  const show = (at: Omit<JumpTarget, "nonce">) => {
    const jump = { ...at, nonce: ++nonce.current };
    setReading((shown) => ({ ...shown, jump }));
  };

  return { ...reading, viewport, goTo, show };
}
