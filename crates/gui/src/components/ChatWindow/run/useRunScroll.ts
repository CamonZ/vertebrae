import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  type UIEvent,
} from "react";
import type { RunPaneScrollRequest } from "../../../chat/chatWorkspace";
import type { useRunLogHistory } from "../../../hooks/useRunLogHistory";
import type { Thread } from "../../thread/types";
import {
  readingAt,
  restoreReading,
  scrollToHeading,
  scrollToSubagent,
} from "./readingPosition";
import { visitTranscript, type VisitTranscript } from "./runThreads";

/** Px from the bottom within which new output keeps the view pinned. */
const PIN_THRESHOLD = 48;

type LogHistory = Pick<
  ReturnType<typeof useRunLogHistory>,
  "run" | "hasMore" | "busy" | "failure" | "older"
>;

const canLoadOlder = ({ hasMore, busy, failure }: LogHistory) =>
  hasMore && !busy && !failure;

/** The thread a request names, or null for the tail. */
function requestedThread({ reading, threadId }: RunPaneScrollRequest) {
  if (threadId !== undefined) return threadId;
  return reading.kind === "row" ? reading.visitId : null;
}

function scrollToThread(
  viewport: HTMLElement,
  threadId: string,
  transcript: VisitTranscript
) {
  // A subagent is not a step of its own, so only the page can tell.
  return transcript.status === "loading"
    ? scrollToSubagent(viewport, threadId)
    : scrollToHeading(viewport, threadId);
}

/**
 * Scrolls to what `request` names if its logs are loaded. `transcript` is that
 * of the step it is in, and null for the tail.
 */
function scrollProgress(
  viewport: HTMLElement,
  { reading, threadId }: RunPaneScrollRequest,
  transcript: VisitTranscript | null
): "arrived" | "loading" | "missing" {
  if (!transcript) {
    viewport.scrollTop = viewport.scrollHeight;
    return "arrived";
  }

  const hasArrived =
    reading?.kind === "row"
      ? restoreReading(viewport, reading, transcript.status === "shown")
      : !!threadId && scrollToThread(viewport, threadId, transcript);
  if (hasArrived) return "arrived";
  return transcript.status === "missing" ? "missing" : "loading";
}

interface RunScrollParams {
  threads: readonly Thread[];
  /** Every visit of the run, oldest first, once known. */
  visitIds: readonly string[];
  history: LogHistory;
  request: RunPaneScrollRequest | null | undefined;
  /** A thread was scrolled to. */
  onArrive: (threadId: string) => void;
}

/**
 * Follows a live run's tail, loads older logs near the top, and answers the
 * pane's scroll requests, loading older logs until their target is complete.
 */
export function useRunScroll({
  threads,
  visitIds,
  history,
  request,
  onArrive,
}: RunScrollParams) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const lastTop = useRef(0);
  const pinnedRef = useRef(true);
  const handledNonce = useRef<number | null>(null);

  // Keep a live run pinned to its tail while the reader is at the bottom.
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const follow = () => {
      if (!pinnedRef.current) return;
      el.scrollTop = el.scrollHeight;
      lastTop.current = el.scrollTop;
    };
    follow();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(follow);
    observer.observe(el);
    if (el.lastElementChild) observer.observe(el.lastElementChild);
    return () => { observer.disconnect(); };
  }, [threads]);

  // The target can lie outside the initial bounded page.
  useEffect(() => {
    const el = scrollRef.current;
    if (!request || !el || !history.run) return;
    if (handledNonce.current === request.nonce) return;

    const targetId = requestedThread(request);
    const progress = scrollProgress(
      el,
      request,
      targetId === null
        ? null
        : visitTranscript(targetId, visitIds, threads, history.hasMore)
    );

    if (progress === "loading") {
      if (canLoadOlder(history)) history.older();
      return;
    }

    handledNonce.current = request.nonce;
    if (progress === "missing") return;
    pinnedRef.current = targetId === null;
    if (request.threadId) onArrive(request.threadId);
  }, [request, threads, visitIds, history, onArrive]);

  const onScroll = (event: UIEvent<HTMLDivElement>) => {
    const el = event.currentTarget;
    const upward = el.scrollTop < lastTop.current;
    lastTop.current = el.scrollTop;
    if (upward && el.scrollTop < 120 && canLoadOlder(history)) history.older();
    pinnedRef.current =
      el.scrollHeight - el.scrollTop - el.clientHeight < PIN_THRESHOLD;
  };

  /** A reader who scrolls by hand is not moved by a request still loading. */
  const onWheel = () => {
    handledNonce.current = request?.nonce ?? null;
  };

  const reading = useCallback(
    () =>
      scrollRef.current
        ? readingAt(scrollRef.current, pinnedRef.current)
        : ({ kind: "tail" } as const),
    []
  );

  return { scrollRef, pinnedRef, onScroll, onWheel, reading };
}
