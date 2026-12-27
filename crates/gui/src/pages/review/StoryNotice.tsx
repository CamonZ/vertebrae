import { useState, type ReactNode } from "react";
import type { BranchReviewDetail, Staleness, StoryMode, StoryState } from "../../bindings";
import { Badge } from "../../components/atoms/Badge";
import { Button } from "../../components/atoms/Button";
import { describeStaleness } from "../reviews/reviewRows";
import { useStoryWriting } from "./useStoryWriting";

type Writing = ReturnType<typeof useStoryWriting>;

const Actions = ({ children }: { children: ReactNode }) => (
  <span className="review-story-actions">{children}</span>
);

function UnderWay({ mode, isTold, writing }: { mode: StoryMode; isTold: boolean; writing: Writing }) {
  const rewriting = isTold
    ? "Writing a new story. The one below stays until it is done."
    : "Writing the story. You can already read the chunks in file order.";

  return (
    <div className="review-notice review-story-notice">
      <p role="status">{mode === "fit" ? "Fitting the new chunks into the story…" : rewriting}</p>
      <Actions>
        <Button size="sm" variant="ghost" disabled={writing.isStopping} onClick={writing.stop}>Stop</Button>
      </Actions>
    </div>
  );
}

/** The branch moved on: by how much, and both ways to catch up. */
function Stale({ stale, writing }: { stale: Staleness; writing: Writing | null }) {
  const [asking, setAsking] = useState(false);

  if (writing && asking) {
    return (
      <div className="review-notice review-story-notice">
        <p role="status">Replace the story? Every chunk is read again. Findings, discussions and reviewed marks stay.</p>
        <Actions>
          <Button size="sm" variant="secondary" disabled={writing.isStarting} onClick={() => { writing.start("rewrite"); setAsking(false); }}>Replace story</Button>
          <Button size="sm" variant="ghost" onClick={() => { setAsking(false); }}>Cancel</Button>
        </Actions>
      </div>
    );
  }
  return (
    <div className="review-notice review-story-notice">
      <Badge intent="warning" dot>Stale story</Badge>
      <p role="status">The code moved since it was written: {describeStaleness(stale)}.</p>
      {writing && (
        <Actions>
          <Button size="sm" variant="primary" disabled={writing.isStarting} onClick={() => { writing.start("fit"); }}>Fit into the story</Button>
          <Button size="sm" variant="ghost" disabled={writing.isStarting} onClick={() => { setAsking(true); }}>Write a new story</Button>
        </Actions>
      )}
    </div>
  );
}

function Missing({ writing }: { writing: Writing }) {
  return (
    <div className="review-notice review-story-notice">
      <p role="status">This review has no story yet.</p>
      <Actions>
        <Button size="sm" variant="secondary" disabled={writing.isStarting} onClick={() => { writing.start("rewrite"); }}>Write the story</Button>
      </Actions>
    </div>
  );
}

const FAILED: Record<StoryMode, string> = {
  fit: "The new chunks could not be fitted into the story",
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
function Failed({ story: { status, stale }, writing }: { story: StoryState; writing: Writing | null }) {
  if (status.kind !== "failed") return null;

  const canRetry = writing && !stale && !writing.isStarting;
  return (
    <Failure
      what={`${FAILED[status.mode]}: ${status.error}`}
      retry={canRetry ? () => { writing.start(status.mode); } : null}
    />
  );
}

/** What there is to say or do about the review's story; nothing while it is current. */
export function StoryNotice({ detail: { review, worktree, story } }: { detail: BranchReviewDetail }) {
  const writing = useStoryWriting(review.id);
  const { status, title, stale } = story;
  if (status.kind === "writing") return <UnderWay mode={status.mode} isTold={title !== null} writing={writing} />;

  // The model reads the branch's files, so it must be checked out.
  const able = worktree !== null && review.revision.chunk_count > 0 ? writing : null;
  return (
    <>
      <Failed story={story} writing={able} />
      {writing.error && <Failure what={writing.error.message} retry={null} />}
      {stale && <Stale stale={stale} writing={able} />}
      {status.kind === "none" && able && <Missing writing={able} />}
    </>
  );
}
