import { useRef, type ReactNode } from "react";
import { Badge } from "../../components/atoms/Badge";
import type { GithubReviewThread, PlacedFinding } from "../../bindings";
import { authorOf, firstLine, lineLabel, type PlacedThread } from "../../components/ChatWindow/workspace/githubReview/model";
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { viewChecks } from "../../components/ChatWindow/workspace/prChecksView";
import { MarkdownContent } from "../../components/shared/MarkdownContent";
import { FindingRow } from "./FindingCard";
import { isOpen, lineOf, stepShowing } from "./findings";
import type { ReviewRemote } from "./useReviewRemote";

function Row({ kind, children, action }: { kind: ReactNode; children: ReactNode; action?: ReactNode }) {
  return (
    <li className="review-check">
      <span>{kind}</span>
      <div className="review-check-what">{children}</div>
      {action}
    </li>
  );
}

function Comment({ thread, placed, onOpen }: { thread: GithubReviewThread; placed: PlacedThread | undefined; onOpen: () => void }) {
  const first = thread.comments.at(0);
  const { path } = thread.anchor;
  const file = path.split("/").at(-1) ?? path;

  return (
    <Row
      kind={<Badge>Comment</Badge>}
      action={placed && (
        <button type="button" className="review-check-open" title={path} onClick={onOpen}>
          {file} {lineLabel(placed)}
        </button>
      )}
    >
      <strong>{authorOf(first)}</strong> {firstLine(first?.body ?? "")}
    </Row>
  );
}

/** Why what the pull request says may be missing something. */
function gapInPr({ entry: { snapshot, read, reviewThreads } }: ReviewRemote): string | null {
  if (reviewThreads.error || (!snapshot && read.status === "failed")) return "Some of the pull request's checks or comments could not be read.";
  return snapshot && reviewThreads.data ? null : "Reading the pull request's checks and comments…";
}

/** Why the list may be missing something. */
function gapOf(remote: ReviewRemote): string | null {
  const { lookup: { answer, error }, pr } = remote;
  if (error || answer?.status === "failed") return "The pull request could not be read, so its checks and comments are not here.";
  if (!answer) return "Looking for a pull request…";
  return pr ? gapInPr(remote) : null;
}

/** Everything that could be wrong, the certain first: what the pull request says, what was reported, then what nobody tried. */
export function WhatToCheck({ reviewId, remote, placedOf, findings, steps, unverified, onChecks, onComment, onFinding }: {
  reviewId: string;
  remote: ReviewRemote;
  placedOf: (threadId: string) => PlacedThread | undefined;
  findings: readonly PlacedFinding[];
  steps: readonly WalkStep[];
  unverified: readonly string[];
  onChecks: () => void;
  onComment: (threadId: string) => void;
  onFinding: (step: WalkStep, line: number) => void;
}) {
  const section = useRef<HTMLElement>(null);
  const { entry } = remote;
  const failed = viewChecks(entry).filter(({ status }) => status === "failed");
  const comments = (entry.reviewThreads.data?.threads ?? []).filter(({ resolved }) => !resolved);
  const gap = gapOf(remote);
  const open = findings.filter(isOpen);
  const closed = findings.filter((placed) => !isOpen(placed));
  const show = (placed: PlacedFinding) => {
    const at = lineOf(placed);
    const step = stepShowing(placed, steps);
    return (
      <FindingRow
        key={placed.finding.id}
        reviewId={reviewId}
        placed={placed}
        onFocusLost={() => { section.current?.focus({ preventScroll: true }); }}
        onOpen={at && step && (() => { onFinding(step, at.line); })}
      />
    );
  };

  return (
    <section ref={section} tabIndex={-1} data-focus-halo="none" className="review-checks" data-held="first" aria-label="What to check">
      <h2>What to check</h2>
      {gap && <p role="status" className="review-meta">{gap}</p>}
      {open.length === 0 && <p className="review-meta">No open findings. That does not prove the change correct.</p>}
      <ul role="list">
        {failed.map(({ check: { id, name, failedStep } }) => (
          <Row
            key={id}
            kind={<Badge intent="error">Check failed</Badge>}
            action={<button type="button" className="review-check-open" onClick={onChecks}>All checks</button>}
          >
            {name}{failedStep && <span className="review-meta"> at {failedStep}</span>}
          </Row>
        ))}
        {comments.map((thread) => (
          <Comment key={thread.id} thread={thread} placed={placedOf(thread.id)} onOpen={() => { onComment(thread.id); }} />
        ))}
        {open.map(show)}
        {unverified.map((text, index) => (
          <Row key={`${String(index)}:${text}`} kind={<Badge>Not verified</Badge>}><MarkdownContent text={text} /></Row>
        ))}
      </ul>
      {closed.length > 0 && (
        <details className="review-closed">
          <summary>{closed.length} closed {closed.length === 1 ? "finding" : "findings"}</summary>
          <ul role="list">{closed.map(show)}</ul>
        </details>
      )}
    </section>
  );
}
