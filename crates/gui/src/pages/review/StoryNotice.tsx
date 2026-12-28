import { useEffect, useRef, type ReactNode } from "react";
import type { BranchReviewDetail, Staleness, StoryMode, StoryState } from "../../bindings";
import { Badge } from "../../components/atoms/Badge";
import { Button } from "../../components/atoms/Button";
import { describeStaleness } from "../reviews/reviewRows";
import { canBeWritten } from "./storyActions";
import type { StoryWriting } from "./useStoryWriting";

const Actions = ({ children }: { children: ReactNode }) => (
  <span className="review-story-actions">{children}</span>
);

function UnderWay({ mode, isTold, writing }: { mode: StoryMode; isTold: boolean; writing: StoryWriting }) {
  const rewriting = isTold
    ? "Writing a new story. The one below stays until it is done."
    : "Writing the story. You can already read the chunks in file order.";

  return (
    <div className="review-notice review-story-notice">
      <p role="status">{mode === "fit" ? "Updating the story with the new chunks…" : rewriting}</p>
      <Actions>
        <Button size="sm" variant="ghost" disabled={writing.isStopping} onClick={writing.stop}>Stop writing</Button>
      </Actions>
    </div>
  );
}

/** Takes the focus, wherever it was asked from, so that Tab leads to the answers. */
function Replace({ writing, onAnswered }: { writing: StoryWriting; onAnswered: () => void }) {
  const question = useRef<HTMLDivElement>(null);
  useEffect(() => { question.current?.focus({ preventScroll: true }); }, []);
  const cancel = () => {
    writing.setAsking(false);
    onAnswered();
  };

  return (
    <div
      ref={question}
      tabIndex={-1}
      role="group"
      aria-label="Replace the story?"
      className="review-notice review-story-notice"
      onKeyDown={(event) => {
        if (event.key !== "Escape") return;
        event.stopPropagation();
        cancel();
      }}
    >
      <p role="status">Replace the story? Every chunk is read again. Findings, discussions and reviewed marks stay.</p>
      <Actions>
        <Button size="sm" variant="secondary" onClick={() => { writing.start("rewrite"); onAnswered(); }}>Replace story</Button>
        <Button size="sm" variant="ghost" onClick={cancel}>Cancel</Button>
      </Actions>
    </div>
  );
}

/** The branch moved on: by how much, and both ways to catch up. */
function Stale({ stale, writing }: { stale: Staleness; writing: StoryWriting | null }) {
  return (
    <div className="review-notice review-story-notice">
      <Badge intent="warning" dot>Stale story</Badge>
      <p role="status">The code moved since it was written: {describeStaleness(stale)}.</p>
      {writing && (
        <Actions>
          <Button size="sm" variant="primary" disabled={writing.isStarting} onClick={() => { writing.start("fit"); }}>Update story</Button>
          <Button size="sm" variant="ghost" disabled={writing.isStarting} onClick={() => { writing.setAsking(true); }}>Rewrite story</Button>
        </Actions>
      )}
    </div>
  );
}

const FAILED: Record<StoryMode, string> = {
  fit: "The story could not be updated",
  rewrite: "The story could not be written",
};

function Failure({ what, retry }: { what: string; retry: (() => void) | null }) {
  return (
    <div className="review-notice review-story-notice">
      <p role="alert">{what}</p>
      {retry && <Actions><Button size="sm" variant="secondary" onClick={retry}>Try again</Button></Actions>}
    </div>
  );
}

/** The last write failed. A stale story has its own ways to go on, below. */
function Failed({ story: { status, stale }, writing }: { story: StoryState; writing: StoryWriting | null }) {
  if (status.kind !== "failed") return null;

  const canRetry = writing && !stale && !writing.isStarting;
  return (
    <Failure
      what={`${FAILED[status.mode]}: ${status.error}`}
      retry={canRetry ? () => { writing.start(status.mode); } : null}
    />
  );
}

/**
 * What there is to say or do about the review's story. Nothing while it is
 * current, or while there is none: the Explainer offers one.
 */
export function StoryNotice({ detail, writing, onAnswered }: {
  detail: BranchReviewDetail;
  writing: StoryWriting;
  /** The question about replacing the story goes, and its focus with it. */
  onAnswered: () => void;
}) {
  const { story, told } = detail;
  const { status, stale } = story;
  if (status.kind === "writing") return <UnderWay mode={status.mode} isTold={told !== null} writing={writing} />;

  const able = canBeWritten(detail) ? writing : null;
  if (able?.asking && told) return <Replace writing={able} onAnswered={onAnswered} />;
  return (
    <>
      <Failed story={story} writing={able} />
      {writing.error && <Failure what={writing.error.message} retry={null} />}
      {stale && <Stale stale={stale} writing={able} />}
    </>
  );
}
