/**
 * A chat's discussion operations that face GitHub: starting a discussion of
 * a GitHub thread's lines, sending discussions and threads to the main chat
 * with the threads they read, and saving a discussion's links to threads.
 * The provider owns capture, catalog sync and turns; this owns how those
 * meet the PR's threads.
 */
import { useCallback, useMemo, type RefObject } from "react";
import { commands, type GithubReviewThread } from "../../bindings";
import { errorMessage } from "../../query/commandResult";
import { useChatStore } from "../../stores/chatStore";
import { getProjectScopeGeneration } from "../../stores/projectScopedStores";
import type { PendingGithubThreadComment } from "./assistantTextComments";
import { unwrapAnchor } from "./reviewAnchors";
import {
  contextThreads,
  isOutdated,
  type CodeSelection,
  type SelectionDiscussions,
} from "./selectionDiscussions";
import type {
  DiscussionActions,
  GithubDiscussResult,
} from "./selectionDiscussionState";
import type { useSelectionDiscussionCatalog } from "./useSelectionDiscussionCatalog";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";
import {
  discussionPlace,
  githubDiscussionAnchor,
  githubDiscussionTarget,
  githubThreadAttachment,
  githubThreadPlace,
} from "./workspace/githubReview/githubDiscussion";
import type { PlacedThread } from "./workspace/githubReview/model";

const UNAVAILABLE: GithubDiscussResult = { opened: false, error: null };

type Catalog = ReturnType<typeof useSelectionDiscussionCatalog>;

export type GithubDiscussionActions = Pick<
  DiscussionActions,
  "discussGithub" | "attachThread" | "attachGithub" | "link" | "unlink"
>;

export function useGithubDiscussionActions({
  controller,
  canAsk,
  parentChatId,
  projectPath,
  worktreePath,
  comparison,
  mapSnapshot,
  snapshotRef,
  capturing,
  mounted,
  callbacks,
  githubThread,
  saveLinks,
  reportCatalogError,
  focus,
}: {
  controller: SelectionDiscussions;
  canAsk: boolean;
  parentChatId?: string;
  projectPath?: string | null;
  worktreePath: string;
  comparison: Catalog["comparison"];
  mapSnapshot: Catalog["mapSnapshot"];
  snapshotRef: RefObject<WorktreeSnapshot | null>;
  /** Shared with the provider's own captures: one capture at a time. */
  capturing: RefObject<boolean>;
  mounted: RefObject<boolean>;
  /** The chat's latest callbacks, read when used. */
  callbacks: RefObject<{
    onAttach(
      anchor: CodeSelection,
      outdated?: boolean,
      question?: string
    ): void;
    onAttachGithub?(comment: PendingGithubThreadComment): void;
  }>;
  githubThread(id: string | null): GithubReviewThread | undefined;
  saveLinks: Catalog["saveLinks"];
  reportCatalogError(error: unknown): void;
  /** Ask for the caret in a discussion's composer. */
  focus(id: string): void;
}): GithubDiscussionActions {
  // A new discussion of a thread's lines that reads the thread; any number
  // of them can share the lines (the card lists those already there).
  const discussGithub = useCallback(
    async (placed: PlacedThread): Promise<GithubDiscussResult> => {
      const shown = comparison();
      const target = shown && githubDiscussionTarget(placed, shown);
      if (
        !canAsk ||
        !parentChatId ||
        !projectPath ||
        capturing.current ||
        !target
      )
        return UNAVAILABLE;
      capturing.current = true;
      const id = crypto.randomUUID();
      const generation = getProjectScopeGeneration();
      try {
        const capture = await unwrapAnchor(
          commands.captureReviewAnchor({
            worktree: worktreePath,
            threadId: id,
            location: target.location,
            range: target.range,
            subject: {
              kind: "github_thread",
              githubThreadId: target.githubThreadId,
            },
            parent: { chatId: parentChatId, projectPath },
          })
        );
        if (!mounted.current || generation !== getProjectScopeGeneration())
          return UNAVAILABLE;
        controller.ask(
          githubDiscussionAnchor(
            target,
            capture.code.replace(/\n$/, ""),
            snapshotRef.current
          ),
          id,
          capture,
          [
            {
              kind: "context",
              threadId: target.githubThreadId,
              commentId: null,
            },
          ]
        );
        // Its own anchor places it from now on: an outdated thread's lines
        // are mapped onto the shown comparison like any discussion's.
        if (snapshotRef.current) mapSnapshot(snapshotRef.current);
        focus(id);
        return { opened: true, id };
      } catch (error) {
        // Said on the thread's card, where it was asked for.
        return generation === getProjectScopeGeneration()
          ? { opened: false, error: errorMessage(error) }
          : UNAVAILABLE;
      } finally {
        capturing.current = false;
      }
    },
    [
      canAsk,
      capturing,
      comparison,
      controller,
      focus,
      mapSnapshot,
      mounted,
      parentChatId,
      projectPath,
      snapshotRef,
      worktreePath,
    ]
  );

  return useMemo<GithubDiscussionActions>(
    () => ({
      discussGithub,
      // A discussion that reads GitHub threads goes with each of them and
      // its transcript, one attachment per thread; one that reads none goes
      // as its selection and question.
      attachThread: (id, question) => {
        const thread = controller.thread(id);
        if (!thread || thread.status.kind === "unreadable") return;
        const threadIds = contextThreads(thread);
        const attachGithub = callbacks.current.onAttachGithub;
        if (threadIds.length === 0 || !attachGithub) {
          callbacks.current.onAttach(
            thread.anchor,
            isOutdated(thread),
            question
          );
          return;
        }
        const session = thread.sessionId
          ? useChatStore.getState().sessions[thread.sessionId]
          : undefined;
        const place = discussionPlace(thread);
        for (const threadId of threadIds)
          attachGithub(
            githubThreadAttachment(
              threadId,
              githubThread(threadId),
              place,
              { id: thread.id, messages: session?.messages ?? [] },
              `github-thread-${threadId}-${thread.id}`
            )
          );
      },
      // The thread alone: each of its discussions sends itself.
      attachGithub: (placed) => {
        callbacks.current.onAttachGithub?.(
          githubThreadAttachment(
            placed.thread.id,
            placed.thread,
            githubThreadPlace(
              placed,
              comparison() ?? null,
              snapshotRef.current
            ),
            null,
            `github-thread-${placed.thread.id}`
          )
        );
      },
      // Saved first: a failure throws to the post that asked, which offers
      // Link discussion and never posts again. A save that answers after a
      // project switch touches nothing here.
      link: async (id, links) => {
        const generation = getProjectScopeGeneration();
        await saveLinks(id, { add: links });
        if (mounted.current && generation === getProjectScopeGeneration())
          controller.link(id, links);
      },
      unlink: async (id, link) => {
        const generation = getProjectScopeGeneration();
        try {
          await saveLinks(id, { remove: link });
        } catch (error) {
          if (generation === getProjectScopeGeneration())
            reportCatalogError(error);
          return;
        }
        if (mounted.current && generation === getProjectScopeGeneration())
          controller.unlink(id, link);
      },
    }),
    [
      callbacks,
      comparison,
      controller,
      discussGithub,
      githubThread,
      mounted,
      reportCatalogError,
      saveLinks,
      snapshotRef,
    ]
  );
}
