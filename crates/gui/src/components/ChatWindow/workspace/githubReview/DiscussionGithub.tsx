/**
 * A private discussion's ways onto GitHub, the same however it started and
 * each its own explicit post: Comment on GitHub starts a thread on its lines
 * once they are published on the PR; Reply on GitHub answers one thread it
 * reads (one composer per thread, apart from every other discussion's).
 * GitHub's answer is established first; only then are the discussion's
 * links saved (posted, and for a new thread read as context), and it stays
 * where it is.
 */
import { useMemo, type ReactNode } from "react";
import {
  commands,
  type GithubPrReviewThreads,
  type GithubReviewThread,
  type ReviewMappingRequest,
} from "../../../../bindings";
import type { ChatMessage } from "../../../../stores/chatStore";
import { unwrapAnchor } from "../../reviewAnchors";
import {
  contextThreads,
  postedLinks,
  type SelectionThread,
} from "../../selectionDiscussions";
import type { DiscussionValue } from "../../selectionDiscussionState";
import { authorOf } from "./model";
import {
  GithubComposer,
  GithubPostButton,
  UnlinkedSlotAlert,
} from "./GithubWriteControls";
import {
  commentSlot,
  discussionReplySlot,
  type NewThreadPlace,
  type WritePort,
} from "./threadWrites";
import {
  unplacedReason,
  usePlaceOnPr,
  type PlaceQuery,
  type PublishedPlace,
} from "./usePlaceOnPr";
import {
  useGithubWrites,
  useWriteSlot,
  type GithubWritesValue,
} from "./threadWritesContext";

/** The discussion's latest answer: what a public post starts from. */
export function latestAnswer(messages: readonly ChatMessage[]): string {
  for (let index = messages.length - 1; index >= 0; index -= 1) {
    const message = messages[index];
    if (
      message.kind === "assistant" &&
      !message.parentToolUseId &&
      message.text.trim()
    )
      return message.text.trim();
  }
  return "";
}

/**
 * Where a line discussion's captured lines are on the PR's published side
 * (its head, or its base for removed lines); null for any other discussion.
 */
export function publishedRequest(
  thread: SelectionThread,
  threads: Pick<GithubPrReviewThreads, "headOid" | "baseOid">
): ReviewMappingRequest | null {
  const { original, capture } = thread.git;
  if (
    original.home.kind !== "worktree" ||
    original.fullFile ||
    thread.status.kind === "unreadable"
  )
    return null;
  const side = original.side === "old" ? "LEFT" : "RIGHT";
  return {
    threadId: thread.id,
    originalBlobId: capture.originalBlobId,
    range: { startLine: original.startLine, line: original.endLine },
    location: {
      path:
        side === "LEFT"
          ? (original.file.oldPath ?? original.path)
          : original.path,
      side,
      source: {
        kind: "worktree",
        commit: side === "LEFT" ? threads.baseOid : threads.headOid,
      },
    },
  };
}

/** Whether the discussion's lines are on the PR, unchanged, and where. */
function usePublishedPlace(
  thread: SelectionThread,
  writes: GithubWritesValue | null
): PublishedPlace | null {
  // Only what the check reads: a reread of the threads leaves it alone.
  const headOid = writes?.threads.headOid;
  const baseOid = writes?.threads.baseOid;
  const request = useMemo(
    () =>
      headOid !== undefined && baseOid !== undefined
        ? publishedRequest(thread, { headOid, baseOid })
        : null,
    [thread, headOid, baseOid]
  );
  const worktree = writes?.worktreePath;
  const query = useMemo<PlaceQuery | null>(
    () =>
      request && worktree
        ? {
            path: request.location.path,
            side: request.location.side,
            map: () =>
              unwrapAnchor(commands.mapReviewThreads(worktree, [request])).then(
                ([mapped]) =>
                  mapped ?? {
                    status: "unavailable",
                    startLine: null,
                    line: null,
                  }
              ),
          }
        : null,
    [request, worktree]
  );
  return usePlaceOnPr(query);
}

export const rangeLabel = ({ path, startLine, line }: NewThreadPlace) =>
  `${path}:${startLine !== null ? `${String(startLine)}–${String(line)}` : line}`;

/** Saves a discussion's links to what it posted, once GitHub has it. */
function linkPort(
  writes: GithubWritesValue,
  discussion: DiscussionValue,
  id: string
): WritePort {
  return writes.port((post) =>
    discussion.link(
      id,
      postedLinks(post.threadId, post.commentId, post.kind === "start")
    )
  );
}

/**
 * The discussion's GitHub actions for its composer's row, and the composers
 * they open: Comment on GitHub for a line discussion on the PR's lines,
 * and Reply on GitHub for each thread it reads that the viewer may answer.
 * Nothing for a discussion with no PR to post to.
 */
export function useDiscussionGithub(
  thread: SelectionThread,
  discussion: DiscussionValue,
  messages: readonly ChatMessage[]
): { action: ReactNode; composer: ReactNode } {
  const writes = useGithubWrites();
  const comment = useDiscussionComment(thread, discussion, messages, writes);
  if (!writes) return { action: null, composer: null };
  const replies = contextThreads(thread).flatMap((threadId) => {
    const github = writes.threads.threads.find(({ id }) => id === threadId);
    return github?.viewerCanReply ? [github] : [];
  });
  const named = replies.length > 1;
  return {
    action: (
      <>
        {comment.action}
        {replies.map((github) => (
          <DiscussionReplyButton
            key={github.id}
            writes={writes}
            discussionId={thread.id}
            github={github}
            named={named}
            seed={() => latestAnswer(messages)}
          />
        ))}
      </>
    ),
    composer: (
      <>
        {comment.composer}
        {replies.map((github) => (
          <DiscussionReplyComposer
            key={github.id}
            writes={writes}
            discussion={discussion}
            discussionId={thread.id}
            github={github}
          />
        ))}
      </>
    ),
  };
}

function DiscussionReplyButton({
  writes,
  discussionId,
  github,
  named,
  seed,
}: {
  writes: GithubWritesValue;
  discussionId: string;
  github: GithubReviewThread;
  /** Several threads to reply to: each button names its thread. */
  named: boolean;
  seed(): string;
}) {
  const key = discussionReplySlot(writes.scope, discussionId, github.id);
  const slot = useWriteSlot(writes.store, key);
  const author = authorOf(github.comments[0]);
  return (
    <GithubPostButton
      disabled={slot.draft !== null || slot.pending !== null}
      title={
        slot.draft !== null
          ? "The reply draft is open below"
          : `Draft a reply to ${author}’s thread from this discussion; posting is separate`
      }
      onClick={() => { writes.store.open(key, seed()); }}
    >
      {named ? `Reply to ${author}` : "Reply on GitHub"}
    </GithubPostButton>
  );
}

/**
 * A discussion's reply to one thread it reads, shown with the discussion
 * itself: wherever the discussion is open (Changes, Discussions), whether
 * or not the thread's card is.
 */
function DiscussionReplyComposer({
  writes,
  discussion,
  discussionId,
  github,
}: {
  writes: GithubWritesValue;
  discussion: DiscussionValue;
  discussionId: string;
  github: GithubReviewThread;
}) {
  const key = discussionReplySlot(writes.scope, discussionId, github.id);
  const author = authorOf(github.comments[0]);
  return (
    <GithubComposer
      store={writes.store}
      slotKey={key}
      title={`Reply to ${author} on GitHub`}
      audience={`#${String(writes.pr.number)}, ${github.anchor.path} · visible to everyone on the PR${
        writes.viewer ? ` as ${writes.viewer}` : ""
      }`}
      textLabel={`Reply to ${author} on GitHub from this discussion`}
      placeholder="Write a reply…"
      posts={[
        {
          label: "Post reply",
          plan: { kind: "reply", threadId: github.id, resolve: false },
        },
      ]}
      port={linkPort(writes, discussion, discussionId)}
      url={github.comments[0]?.url ?? null}
    />
  );
}

/** Comment on GitHub: a new thread on the discussion's published lines. */
function useDiscussionComment(
  thread: SelectionThread,
  discussion: DiscussionValue,
  messages: readonly ChatMessage[],
  writes: GithubWritesValue | null
): { action: ReactNode; composer: ReactNode } {
  const published = usePublishedPlace(thread, writes);
  const key = commentSlot(writes?.scope ?? "", thread.id);
  const slot = useWriteSlot(writes?.store, key);
  if (!writes) return { action: null, composer: null };
  // A posted comment whose links failed is offered Link discussion wherever
  // the lines now check: it is on GitHub, whatever the PR head says.
  const port = linkPort(writes, discussion, thread.id);
  const unlinked = (
    <UnlinkedSlotAlert store={writes.store} slotKey={key} port={port} />
  );
  if (!published) return { action: null, composer: unlinked };
  const place = published.kind === "published" ? published.place : null;
  const action = (
    <GithubPostButton
      disabled={!place || slot.draft !== null}
      title={
        published.kind !== "published"
          ? unplacedReason(published, writes.pr.number)
          : `Start a GitHub thread on ${rangeLabel(published.place)}; posting is separate`
      }
      onClick={() => { writes.store.open(key, latestAnswer(messages)); }}
    >
      Comment on GitHub
    </GithubPostButton>
  );
  const composer = place && (
    <GithubComposer
      store={writes.store}
      slotKey={key}
      title="Comment on GitHub"
      audience={`starts a thread on #${String(writes.pr.number)}, ${rangeLabel(place)} · visible to everyone on the PR${
        writes.viewer ? ` as ${writes.viewer}` : ""
      }`}
      textLabel="Comment on GitHub"
      placeholder="Write a comment…"
      posts={[
        {
          label: "Post comment",
          plan: {
            kind: "start",
            pullRequestId: writes.threads.pullRequestId,
            place,
          },
        },
      ]}
      port={port}
      url={`${writes.pr.url}/files`}
    />
  );
  return {
    action,
    composer: composer ?? (
      <>
        {unlinked}
        {/* Only a draft is kept; a posted comment has none. */}
        {(slot.draft !== null || slot.discarded !== null) && (
          <p className="gh-mute gh-thread-note" role="status">
            Your comment draft is kept;{" "}
            {published.kind === "unavailable"
              ? `these lines can’t be checked against PR #${String(writes.pr.number)} yet.`
              : published.kind === "checking"
                ? `checking these lines against PR #${String(writes.pr.number)}…`
                : `these lines aren’t on PR #${String(writes.pr.number)} yet.`}
          </p>
        )}
      </>
    ),
  };
}
