import { useImperativeHandle, useMemo, useRef, useState, type Ref, type RefObject } from "react";
import type { BranchReviewDetail, ReviewRecord } from "../../bindings";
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
import type { WalkStep } from "../../components/ChatWindow/workspace/hunkWalk/walkSteps";
import { Explainer, type ExplainerPlace } from "./Explainer";
import { ReviewDiscussions } from "./ReviewDiscussions";
import { ReviewWalk } from "./ReviewWalk";
import { useReviewPlace, type ReviewPlace, type Subject } from "./useReviewPlace";
import type { ReviewRemote } from "./useReviewRemote";
import type { StoryWriting } from "./useStoryWriting";
import type { Tab } from "./useViewSwitch";

/** What the page asks of the code it shows. */
export type CodeHandle = Pick<ReviewPlace, "keepLine">;

/** The branch alone says which pull request is its own: no link can change. */
const alwaysLinked = () => true;
const noFileList = () => undefined;

interface ReviewReadingProps {
  detail: BranchReviewDetail;
  latest: Subject;
  remote: ReviewRemote;
  writing: StoryWriting;
  /** The whole page, whose bar opens the list of comments. */
  pane: RefObject<HTMLElement | null>;
  tab: Tab;
  showCode: () => void;
  code: Ref<CodeHandle>;
  openChecks: () => void;
  commentsOpen: boolean;
  setCommentsOpen: (open: boolean) => void;
}

/** The pull request's comments on the shown revision's lines. */
function useComments(
  { detail, remote, pane, showCode, commentsOpen, setCommentsOpen }: ReviewReadingProps,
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
      number: pr?.number ?? null,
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
    jumpToFile: (path, focusHeader = false, location) => {
      show({ ...location, path, focusHeader });
      showCode();
    },
  });
}

/** Whether there is nothing to show: what was found on code that is gone stays listed. */
const isEmpty = ({ revision: { steps }, findings }: ReviewPlace, tab: Tab) =>
  steps.length === 0 && (tab === "changes" || findings.length === 0);

/** Why there is nothing to read. */
function Empty({ review: { branch, base, merged } }: { review: ReviewRecord }) {
  return (
    <div role="status" className="review-empty">
      {merged?.commits_missing ? (
        <EmptyState
          title="Changes not found"
          description={`${branch} was merged into ${shortRef(base)}, but its commits are not in this repository and could not be fetched.`}
        />
      ) : (
        <EmptyState title="No changes" description={`${branch} has nothing that ${shortRef(base)} does not.`} />
      )}
    </div>
  );
}

/** What the page is on: the change explained, or its code. */
function View({ detail, remote, writing, tab, showCode, openChecks, reading, comments }: ReviewReadingProps & {
  reading: ReviewPlace;
  comments: ReturnType<typeof useComments>;
}) {
  const { story, current, goTo } = reading;
  const explainerPlace = useRef<ExplainerPlace | null>(null);
  const { placement: { model }, revealThread } = comments;
  /** Whether the code was read yet: until then the page opens on no chapter. */
  const [hasRead, setHasRead] = useState(tab === "changes");
  if (tab === "changes" && !hasRead) setHasRead(true);

  if (isEmpty(reading, tab)) return <Empty review={detail.review} />;
  if (tab === "changes") return <ReviewWalk detail={detail} reading={reading} comments={comments} />;

  const read = hasRead && current ? story?.byStep.get(current.id) : undefined;
  return (
    <Explainer
      detail={detail}
      reading={reading}
      remote={remote}
      writing={writing}
      lastRead={read?.chapter ?? null}
      kept={explainerPlace}
      placedOf={(id) => model?.byThread.get(id)}
      onChecks={openChecks}
      onComment={revealThread}
      onFinding={(step, line) => {
        goTo(step, { path: step.path, side: "new", line });
        showCode();
      }}
      onOpen={(step: WalkStep) => {
        goTo(step);
        showCode();
      }}
      onRead={showCode}
    />
  );
}

/** One view of a revision, and beside it the pull request's comments. */
export function ReviewReading(props: ReviewReadingProps) {
  const { detail, remote, latest } = props;
  const { id, branch } = detail.review;
  const reading = useReviewPlace(id, latest);
  const { keepLine } = reading;
  useImperativeHandle(props.code, () => ({ keepLine }), [keepLine]);
  const comments = useComments(props, reading);
  const writes = useGithubWritesValue(
    useThreadWritesStore(id), remote.root, branch, remote.pr, remote.entry.reviewThreads.data, alwaysLinked
  );
  const { placement } = comments;

  return (
    <GithubWritesContext.Provider value={writes}>
      <div className="review-reading">
        <ReviewDiscussions detail={detail} revision={reading.revision}>
          <View {...props} reading={reading} comments={comments} />
        </ReviewDiscussions>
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
