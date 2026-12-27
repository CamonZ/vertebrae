import { useMemo, type RefObject } from "react";
import type { BranchReviewDetail } from "../../bindings";
import { EmptyState } from "../../components/molecules/EmptyState";
import { ReviewRail } from "../../components/ChatWindow/workspace/githubReview/ReviewRail";
import {
  GithubWritesContext,
  useGithubWritesValue,
  useThreadWritesStore,
} from "../../components/ChatWindow/workspace/githubReview/threadWritesContext";
import { useWorktreeReview } from "../../components/ChatWindow/workspace/githubReview/useWorktreeReview";
import { openThreadCount } from "../../query/githubPrView";
import { shortRef } from "../../utils/gitRef";
import { ReviewWalk } from "./ReviewWalk";
import type { Revision } from "./revision";
import { useReviewPlace, type ReviewPlace } from "./useReviewPlace";
import type { ReviewRemote } from "./useReviewRemote";

/** The branch alone says which pull request is its own: no link can change. */
const alwaysLinked = () => true;
const noFileList = () => undefined;

interface ReviewReadingProps {
  detail: BranchReviewDetail;
  latest: Revision;
  remote: ReviewRemote;
  /** The whole page, whose bar opens the list of comments. */
  pane: RefObject<HTMLElement | null>;
  commentsOpen: boolean;
  setCommentsOpen: (open: boolean) => void;
}

/** The pull request's comments on the shown revision's lines, as the Changes view has them. */
function useComments(
  { detail, remote, pane, commentsOpen, setCommentsOpen }: ReviewReadingProps,
  { revision: { changes, parsed }, show }: ReviewPlace
) {
  const { branch } = detail.review;
  const { pr, root, entry, standing } = remote;
  const { reviewThreads } = entry;
  const hunksByFile = useMemo(
    () => changes.files.map((_, index) => (parsed.at(index)?.files ?? []).flatMap(({ hunks }) => hunks)),
    [changes.files, parsed]
  );

  return useWorktreeReview({
    worktreePath: root,
    prBranch: branch,
    pr: {
      association: pr && { status: "linked", branch, repo: `${pr.owner}/${pr.repo}`, pr, readOnly: false },
      reviewThreads,
      openThreads: openThreadCount(reviewThreads),
    },
    comparison: changes.comparison,
    // Placed again once the commit they were written on is here.
    generation: standing?.sync.state === "not_fetched" ? 0 : 1,
    files: changes.files,
    hunksByFile,
    reviewOpen: commentsOpen && !!pr,
    setReviewOpen: setCommentsOpen,
    pane,
    filesOpen: false,
    hideFiles: noFileList,
    jumpToFile: (path, focusHeader = false, location) => { show({ ...location, path, focusHeader }); },
  });
}

/** What a revision changes, and beside it the pull request's comments. */
export function ReviewReading(props: ReviewReadingProps) {
  const { detail, remote, latest } = props;
  const { id, branch, base } = detail.review;
  const reading = useReviewPlace(latest);
  const comments = useComments(props, reading);
  const writes = useGithubWritesValue(
    useThreadWritesStore(id), remote.root, branch, remote.pr, remote.entry.reviewThreads.data, alwaysLinked
  );
  const { placement } = comments;

  return (
    <GithubWritesContext.Provider value={writes}>
      <div className="review-reading">
        {reading.revision.steps.length > 0 ? (
          <ReviewWalk detail={detail} reading={reading} comments={comments} />
        ) : (
          <div role="status" className="review-empty">
            <EmptyState title="No changes" description={`${branch} has nothing that ${shortRef(base)} does not.`} />
          </div>
        )}
        {comments.showRail && (
          <ReviewRail
            railRef={comments.railRef}
            prNumber={placement.prNumber}
            model={placement.model}
            loading={placement.loading}
            error={placement.error}
            threads={comments.rail}
            onClose={comments.closeRail}
          />
        )}
      </div>
    </GithubWritesContext.Provider>
  );
}
