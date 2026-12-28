import type { BranchStanding, ReviewRecord } from "../../bindings";
import { Button } from "../../components/atoms/Button";
import { GitHubGlyph, PrNumber, PrStateBadge } from "../../components/ChatWindow/GithubPr";
import { REVIEW_TOGGLE_ATTRIBUTE } from "../../components/ChatWindow/workspace/githubReview/useReviewController";
import { CheckCounts, ChecksRefreshLine, PrChecksDrawer } from "../../components/ChatWindow/workspace/PrChecks";
import { countChecks, viewChecks } from "../../components/ChatWindow/workspace/prChecksView";
import { GithubFailureText } from "../../components/ChatWindow/workspace/PrFailure";
import { useRefreshReviews } from "../../hooks/useRefreshReviews";
import { useChecksFreshness } from "../../hooks/useWorktreePr";
import { openThreadCount } from "../../query/githubPrView";
import type { LinkedPr } from "../../query/prLinks";
import { formatDateTime } from "../../utils/formatDateTime";
import { shortRef, shortSha } from "../../utils/gitRef";
import { isAbsoluteHttpUrl, openExternalUrl } from "../../utils/openExternalUrl";
import { Refresh } from "../reviews/Refresh";
import { isBehind, refusalSentence, syncSentence } from "../reviews/branchSync";
import { plural } from "../reviews/reviewRows";
import { CiTimeline } from "./CiTimeline";
import type { ReviewRemote } from "./useReviewRemote";
import "../../components/ChatWindow/workspace/prAssociation.css";
import "../../components/ChatWindow/workspace/githubReview/githubReview.css";

const CHECKS_ID = "review-checks";

/** Something the bar opens, here or beside the page. */
export interface BarEntry {
  open: boolean;
  onToggle: () => void;
}

/** Why no pull request is shown. The rest of the page works without one. */
function NoPullRequest({ lookup: { answer, error } }: Pick<ReviewRemote, "lookup">) {
  const failure = answer?.status === "failed" ? <GithubFailureText failure={answer.failure} /> : error?.message;
  if (failure) return <span role="alert">Pull request not shown: {failure}</span>;
  if (!answer) return <span role="status">Looking for a pull request…</span>;
  return <span>{answer.status === "not_applicable" ? `No pull request: ${answer.reason}` : "No pull request"}</span>;
}

function PullRequest({ pr }: { pr: LinkedPr }) {
  const content = <><GitHubGlyph size="xs" /><PrNumber number={pr.number} /><PrStateBadge state={pr.state} /></>;
  if (!isAbsoluteHttpUrl(pr.url)) return <span className="review-bar-part" title={pr.title}>{content}</span>;

  return (
    <button
      type="button"
      className="pr-checks-toggle"
      title={pr.title}
      aria-label={`Open pull request #${String(pr.number)} on GitHub, ${pr.state ?? "state not known"}`}
      onClick={() => { openExternalUrl(pr.url); }}
    >
      {content}
    </button>
  );
}

function Checks({ remote, pr, checks: { open, onToggle } }: { remote: ReviewRemote; pr: LinkedPr; checks: BarEntry }) {
  const { entry, rerun, cancel, refresh } = remote;
  const { now, freshness } = useChecksFreshness(entry);
  const checks = viewChecks(entry);

  return (
    <>
      {entry.snapshot && (
        <button type="button" className="pr-checks-toggle" aria-expanded={open} aria-controls={open ? CHECKS_ID : undefined} onClick={onToggle}>
          <CheckCounts counts={countChecks(checks)} />
        </button>
      )}
      {freshness.kind !== "fresh" && <ChecksRefreshLine freshness={freshness} now={now} onRefresh={refresh} />}
      {open && entry.snapshot && (
        <PrChecksDrawer
          id={CHECKS_ID} prNumber={pr.number} checks={checks} truncated={entry.snapshot.truncated} now={now}
          timeline={<CiTimeline pr={pr} checks={entry.snapshot.checks} truncated={entry.snapshot.truncated} />}
          onRerun={(id) => void rerun(id)} onCancel={(id) => void cancel(id)}
        />
      )}
    </>
  );
}

function Comments({ remote, comments: { open, onToggle } }: { remote: ReviewRemote; comments: BarEntry }) {
  const { reviewThreads } = remote.entry;
  const unresolved = openThreadCount(reviewThreads);
  if (!reviewThreads.data)
    return reviewThreads.error ? <span role="alert">Comments not shown: <GithubFailureText failure={reviewThreads.error} /></span> : null;
  if (reviewThreads.data.threads.length === 0) return null;

  return (
    <button type="button" className="pr-checks-toggle" aria-expanded={open} {...{ [REVIEW_TOGGLE_ATTRIBUTE]: "" }} onClick={onToggle}>
      {unresolved > 0 ? plural(unresolved, "open comment") : "No open comments"}
    </button>
  );
}

function Update({ update }: Pick<ReviewRemote, "update">) {
  const refusal = update.data?.kind === "refused" ? refusalSentence(update.data.reason) : null;
  const problem = update.error ? `Not updated: ${update.error.message}` : refusal;

  return (
    <>
      {problem && !update.isPending && <span role="alert">{problem}</span>}
      <Button size="sm" variant="secondary" aria-disabled={update.isPending || undefined} onClick={() => { if (!update.isPending) update.mutate(); }}>
        {update.isPending ? "Updating…" : "Update"}
      </Button>
    </>
  );
}

/** GitHub or the remote could not be asked, so what is shown is what was last known. */
function OutOfDate({ remote: { entry, lookup, remote, standing } }: { remote: ReviewRemote }) {
  const { fetchError } = useRefreshReviews();
  const fetchFailure = fetchError ?? (standing ? remote.error : null);
  // Said already where the pull request is missing, or beside checks that could not be read either.
  const isSaid = !lookup.answer || lookup.answer.status === "failed" || entry.read.status === "failed";
  const reason = lookup.failure ? <GithubFailureText failure={lookup.failure} /> : lookup.error?.message;

  return (
    <>
      {!isSaid && reason && <span role="alert">Pull request may be out of date: {reason}</span>}
      {fetchFailure && <span role="alert">May be out of date: {fetchFailure.message}</span>}
    </>
  );
}

function Standing({ standing, asking }: { standing: BranchStanding; asking: boolean }) {
  const comparing = standing.sync.state === "not_fetched" && asking;
  return (
    <span role="status" data-behind={isBehind(standing.sync) || undefined}>
      {comparing ? `Comparing with ${standing.remote ?? "GitHub"}…` : syncSentence(standing)}
    </span>
  );
}

const NotCompared = ({ pr, error }: { pr: LinkedPr | null; error: Error | null }) =>
  error && pr?.state !== "merged" && <span role="alert">Not compared with the remote: {error.message}</span>;

function SyncState({ remote: { standing, standingError, remote, head, pr, update } }: { remote: ReviewRemote }) {
  if (!standing) return <NotCompared pr={pr} error={standingError} />;

  const { state } = standing.sync;
  const checked = pr && head && (state === "ahead" || state === "diverged") ? shortSha(head) : null;
  return (
    <>
      <Standing standing={standing} asking={remote.asking} />
      {checked && <span>Checks ran on <span className="review-commits">{checked}</span>, without them</span>}
      {state === "behind" && <Update update={update} />}
    </>
  );
}

/**
 * The branch has landed: what it does not share with its remote is no longer
 * work to do, except commits that are only there.
 */
function Merged({ at, base, remote }: { at: string | null; base: string; remote: ReviewRemote }) {
  return (
    <>
      <span role="status">
        Merged into {shortRef(base)}
        {at && <> on <time dateTime={at}>{formatDateTime(at)}</time></>}
      </span>
      {remote.standing?.sync.state === "behind" && <SyncState remote={remote} />}
    </>
  );
}

/**
 * Where the branch stands outside this machine: its pull request with the
 * checks and comments, and what the two sides do not share.
 */
export function BranchBar({ review: { merged, base }, remote, checks, comments }: { review: ReviewRecord; remote: ReviewRemote; checks: BarEntry; comments: BarEntry }) {
  const { pr } = remote;
  return (
    <div className="review-bar" role="group" aria-label="Branch status">
      {pr ? (
        <>
          <PullRequest pr={pr} />
          <Checks remote={remote} pr={pr} checks={checks} />
          <Comments remote={remote} comments={comments} />
        </>
      ) : (
        <NoPullRequest lookup={remote.lookup} />
      )}
      <span className="review-sync">
        <OutOfDate remote={remote} />
        {merged ? <Merged at={merged.at} base={base} remote={remote} /> : <SyncState remote={remote} />}
        <Refresh readAt={remote.lookup.readAt} />
      </span>
    </div>
  );
}
