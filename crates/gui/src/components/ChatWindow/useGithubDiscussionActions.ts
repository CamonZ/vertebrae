/**
 * A chat's discussion operations that face GitHub: sending discussions to
 * the main chat with the threads they read, and saving a discussion's links
 * to threads.
 */
import { useMemo, type RefObject } from "react";
import type { GithubReviewThread } from "../../bindings";
import { useChatStore } from "../../stores/chatStore";
import { getProjectScopeGeneration } from "../../stores/projectSelection";
import type { PendingGithubThreadComment } from "./assistantTextComments";
import {
  contextThreads,
  isOutdated,
  type CodeSelection,
  type SelectionDiscussions,
} from "./selectionDiscussions";
import type { DiscussionActions } from "./selectionDiscussionState";
import type { useSelectionDiscussionCatalog } from "./useSelectionDiscussionCatalog";
import {
  discussionPlace,
  githubThreadAttachment,
} from "./workspace/githubReview/githubDiscussion";

type Catalog = ReturnType<typeof useSelectionDiscussionCatalog>;

export type GithubDiscussionActions = Pick<
  DiscussionActions,
  "attachThread" | "link" | "unlink"
>;

export function useGithubDiscussionActions({
  controller,
  mounted,
  callbacks,
  githubThread,
  saveLinks,
  reportCatalogError,
}: {
  controller: SelectionDiscussions;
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
}): GithubDiscussionActions {
  return useMemo<GithubDiscussionActions>(
    () => ({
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
      controller,
      githubThread,
      mounted,
      reportCatalogError,
      saveLinks,
    ]
  );
}
