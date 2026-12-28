import type { ReactNode } from "react";
import type { BranchStanding, GithubPrChecks, GithubPullRequest } from "../../bindings";
import { GitHubGlyph, PrNumber } from "../../components/ChatWindow/GithubPr";
import { PR_STATE_LABEL } from "../../components/ChatWindow/githubPrState";
import { CheckGlyph } from "../../components/ChatWindow/workspace/CheckGlyph";
import { CHECK_STATUS_ORDER, checkCountsLabel, countChecks, viewChecks } from "../../components/ChatWindow/workspace/prChecksView";
import { GithubFailureText } from "../../components/ChatWindow/workspace/PrFailure";
import type { FoundPr, useBranchPrs } from "../../hooks/useBranchRemotes";
import { isBehind, syncLabel } from "./branchSync";

export function PrMark({ pr }: { pr: GithubPullRequest }) {
  return (
    <span className="reviews-pr" title={`${PR_STATE_LABEL[pr.state]}: ${pr.title}`}>
      <GitHubGlyph size="xs" /><PrNumber number={pr.number} /><span>{PR_STATE_LABEL[pr.state]}</span>
    </span>
  );
}

/** The one status that matters most: a failure before anything else. */
function WorstCheck({ checks }: { checks: GithubPrChecks }) {
  const counts = countChecks(viewChecks({ snapshot: checks, reruns: {}, cancels: {} }));
  const worst = CHECK_STATUS_ORDER.find((status) => counts[status] > 0);
  if (!worst) return null;
  return (
    <span className="reviews-pr" title={`Checks: ${checkCountsLabel(counts)}`}>
      <CheckGlyph status={worst} /><span className="sr-only">Checks {worst}</span>
    </span>
  );
}

/** The pull request and its worst check, then what the two sides do not share. */
export function RemoteCell({ pr, checks, standing }: { pr: FoundPr | null; checks: GithubPrChecks | undefined; standing: BranchStanding | undefined }) {
  return (
    <span className="reviews-outside">
      {pr && <PrMark pr={pr.pr} />}
      {checks && <WorstCheck checks={checks} />}
      {standing && <span data-behind={isBehind(standing.sync) || undefined}>{syncLabel(standing.sync)}</span>}
    </span>
  );
}

/** One quiet line for a whole list: it works without GitHub. */
export function PrsMissing({ lookup: { error, failure, isMissing }, action }: { lookup: Pick<ReturnType<typeof useBranchPrs>, "error" | "failure" | "isMissing">; action?: ReactNode }) {
  const reason = failure ? <GithubFailureText failure={failure} /> : error?.message;
  if (!reason) return null;
  return (
    <p className="reviews-missing" role="status">
      <span>{isMissing ? "Some pull requests are not shown" : "Pull requests may be out of date"}: {reason}</span>
      {action}
    </p>
  );
}
