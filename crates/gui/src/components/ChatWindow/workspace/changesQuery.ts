import { useMemo } from "react";
import type {
  ComparisonRequest,
  ComparisonSnapshot,
  GithubFailure,
  LocalWork,
  PublishedPr,
  ReviewStoryPr,
  ScoreTarget,
} from "../../../bindings";
import type { ChangesSource } from "../../../stores/chatSideColumnStore";
import type { PublishedPrRead } from "../../../stores/worktreePrStore";

/** What Changes loads: a chosen comparison, or a linked PR's own changes. */
export type ChangesQuery =
  | { kind: "comparison"; request: ComparisonRequest }
  | { kind: "pr"; branch: string; pr: PublishedPr };

/**
 * The comparison Changes shows. The PR view waits (`query: null`) until the
 * PR's commits are read; the worktree view names a linked PR to switch to.
 */
export type ShownComparison =
  | { view: "worktree"; query: ChangesQuery; prNumber: number | null }
  | {
      view: "pr";
      prNumber: number;
      query: ChangesQuery | null;
      failure: GithubFailure | null;
    };

/** The PR view while a PR is linked and chosen; else the chosen comparison. */
export function shownComparison(
  source: ChangesSource,
  published: PublishedPrRead | null,
  branch: string | null,
  request: ComparisonRequest
): ShownComparison {
  const worktree: ShownComparison = {
    view: "worktree",
    query: { kind: "comparison", request },
    prNumber: published && branch ? published.prNumber : null,
  };
  if (source !== "pr" || !published || !branch) return worktree;
  return {
    view: "pr",
    prNumber: published.prNumber,
    query:
      published.status === "ready"
        ? { kind: "pr", branch, pr: published.pr }
        : null,
    failure: published.status === "failed" ? published.failure : null,
  };
}

/** `shownComparison`, the same object for as long as it means the same. */
export function useShownComparison(
  source: ChangesSource,
  published: PublishedPrRead | null,
  branch: string | null,
  request: ComparisonRequest
): ShownComparison {
  // Keyed by value: the PR read and the request are new objects on renders
  // that change nothing.
  const key = JSON.stringify(
    shownComparison(source, published, branch, request)
  );
  return useMemo(() => JSON.parse(key) as ShownComparison, [key]);
}

/**
 * Whether the shown changes are committed only (read-only documents). A PR
 * view reaches the working tree only on the PR's branch, which its load
 * reports; until then it is read-only.
 */
export const isCommittedOnly = (
  query: ChangesQuery | null,
  loaded: ComparisonSnapshot | null
) =>
  query?.kind === "comparison"
    ? query.request.target.kind !== "working_tree"
    : !loaded?.working_tree;

/** The local work the PR view leaves out, in words; null when there is none. */
export function localWorkText({ commits, uncommitted }: LocalWork) {
  const parts = [
    commits > 0 && `${commits} local ${commits === 1 ? "commit" : "commits"}`,
    uncommitted && "uncommitted edits",
  ].filter(Boolean);
  if (parts.length === 0) return null;
  const verb = commits === 1 && !uncommitted ? "isn't" : "aren't";
  const text = `${parts.join(" and ")} ${verb} on the PR head yet.`;
  return text[0].toUpperCase() + text.slice(1);
}

export const storyPr = (repo: string, number: number): ReviewStoryPr | null => {
  const [owner, name, ...rest] = repo.split("/");
  return owner && name && !rest.length ? { owner, repo: name, number } : null;
};

/**
 * Where a comparison's scores are kept: the linked ticket's one artifact,
 * whatever is shown. It is the PR's only while the shown snapshot is the
 * PR's published base and head.
 */
export function scoreTargetFor(
  query: ChangesQuery | null,
  comparison: ComparisonSnapshot | null,
  ticketId: string | null | undefined
): ScoreTarget | null {
  if (!ticketId) return null;
  const published =
    query?.kind === "pr" &&
    comparison &&
    !comparison.working_tree &&
    comparison.selected_base_commit === query.pr.baseOid &&
    comparison.target_commit === query.pr.headOid &&
    query.pr.number;
  const pr = published ? storyPr(query.pr.repo, query.pr.number) : null;
  return pr
    ? { kind: "pull_request", ticket_id: ticketId, pr }
    : { kind: "ticket", ticket_id: ticketId };
}
