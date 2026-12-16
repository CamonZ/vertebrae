import {restoreDiscussions} from "../../query/localChatSessionQueries";
import { useCallback, useEffect, useRef } from "react";
import {
  commands,
  events,
  type ReviewThread,
  type ReviewThreadLink,
  type ReviewMappingRequest,
} from "../../bindings";
import { unwrapCommand } from "../../query/commandResult";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import {
  getProjectScopeGeneration,
  useProjectScopeGeneration,
} from "../../stores/projectSelection";
import {
  findDiscussionSession,
  matchesDiscussion,
  placeWorktreeDiscussions,
  readSavedDiscussion,
  sameCapture,
  savedLinks,
  snippetKey,
} from "./restoreSelectionDiscussions";
import { reviewLocation, reviewRange, unwrapAnchor } from "./reviewAnchors";
import {
  mappedPosition,
  samePosition,
  SelectionDiscussionPositions,
  type PositionWrite,
} from "./selectionDiscussionPositions";
import { SelectionDiscussionCatalogRows } from "./selectionDiscussionCatalogRows";
import {
  sameLinks,
  wireLink,
  type DiscussionLink,
  type SelectionDiscussions,
  type SelectionThread,
} from "./selectionDiscussions";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";

interface Options {
  controller: SelectionDiscussions;
  projectPath?: string | null;
  parentChatId?: string;
  worktreePath: string;
  report(error: unknown): void;
  reportMapping(error: unknown | null): void;
}

/** A discussion in a worktree diff, once asked, can edit the lines it is on. */
function followsOwnEdits(
  thread: SelectionThread
): thread is SelectionThread & { sessionId: string } {
  const { original } = thread.git;
  return (
    !!thread.sessionId &&
    original.home.kind === "worktree" &&
    !original.fullFile &&
    original.side === "new" &&
    thread.status.kind !== "unreadable"
  );
}

export function useSelectionDiscussionCatalog({
  controller,
  projectPath,
  parentChatId,
  worktreePath,
  report,
  reportMapping,
}: Options) {
  const generation = useProjectScopeGeneration();
  const snapshot = useRef<WorktreeSnapshot | null>(null);
  const scope = useRef<{
    reconcile(next: WorktreeSnapshot, changed: boolean): void;
    noteWriter(): ((threadId: string) => Promise<void>) | undefined;
    saveLinks(
      threadId: string,
      update:
        | { kind: "add_links"; links: ReviewThreadLink[] }
        | { kind: "remove_link"; link: ReviewThreadLink }
    ): Promise<void>;
    delete(threadId: string): Promise<void>;
  }>(null);

  useEffect(() => {
    if (!parentChatId || !projectPath || !worktreePath) return;
    const parent = parentChatId;
    const binding = { projectPath, parentChatId, worktreePath };
    let disposed = false;
    let listening = true;
    let indexLoaded = false;
    let projectId: string | undefined;
    let refreshVersion = 0;
    let snapshotVersion = 0;
    const rows = new SelectionDiscussionCatalogRows();
    const snippets = new Map<string, Promise<string>>();
    const positions = new SelectionDiscussionPositions();
    const following = new Set<string>();
    const followAgain = new Set<string>();
    const followed = new Set<string>();
    const retiring = new Map<string, Promise<void>>();
    const release: (() => void)[] = [];
    const current = () =>
      !disposed && generation === getProjectScopeGeneration();
    const reportCurrent = (error: unknown) => {
      if (current()) report(error);
    };

    function mappingRequest(
      { id, git }: SelectionThread,
      next: WorktreeSnapshot | null
    ): ReviewMappingRequest {
      return {
        threadId: id,
        originalBlobId: git.capture.originalBlobId,
        range: reviewRange(git.original),
        location: reviewLocation(git.original, parent, next?.comparison),
      };
    }

    function map(next: WorktreeSnapshot | null, ids?: ReadonlySet<string>) {
      if (!ids) snapshotVersion++;
      const version = snapshotVersion;
      const byCheckout = new Map<string, ReviewMappingRequest[]>();
      for (const thread of controller.getSnapshot().threads) {
        const { original } = thread.git;
        if (
          original.home.kind !== "worktree" ||
          original.fullFile?.turn ||
          (!next && !original.fullFile) ||
          thread.status.kind === "unreadable" ||
          (ids && !ids.has(thread.id))
        )
          continue;
        const checkout = original.fullFile?.checkout ?? worktreePath;
        const requests = byCheckout.get(checkout) ?? [];
        requests.push(mappingRequest(thread, next));
        byCheckout.set(checkout, requests);
      }
      if (!byCheckout.size) return;
      void Promise.allSettled(
        [...byCheckout].map(([checkout, requests]) =>
          unwrapAnchor(commands.mapReviewThreads(checkout, requests))
        )
      )
        .then((results) => {
          if (!current() || version !== snapshotVersion) return;
          const live = results.flatMap((result) =>
            result.status === "fulfilled"
              ? result.value.filter(({ threadId }) => !rows.isDeleted(threadId))
              : []
          );
          controller.applyMappings(next, live);
          const failed = results.find((result) => result.status === "rejected");
          reportMapping(failed?.reason ?? null);
          for (const { threadId } of live) savePosition(threadId);
          for (const { threadId, status } of live)
            if (status === "outdated") followOnce(threadId);
        })
        .catch(reportCurrent);
    }

    /**
     * Moves a discussion's anchor onto the lines its own edit left, so the
     * thread stays on the code it changed. Changes and the edit's record
     * arrive in either order, so both ask; one request per thread runs,
     * and an edit recorded meanwhile asks again once it settles.
     */
    function follow(id: string) {
      const thread = controller.thread(id);
      if (!projectId || !thread || !followsOwnEdits(thread)) return;
      if (following.has(id)) {
        followAgain.add(id);
        return;
      }
      following.add(id);
      void unwrapAnchor(
        commands.followDiscussionEdit({
          projectId,
          worktree: worktreePath,
          sessionId: thread.sessionId,
          thread: mappingRequest(thread, snapshot.current),
        })
      )
        .catch(reportCurrent)
        .finally(() => {
          following.delete(id);
          if (followAgain.delete(id) && current()) follow(id);
        });
    }

    /** An outdated thread asks once per anchor: its edit may predate this view. */
    function followOnce(id: string) {
      const thread = controller.thread(id);
      if (!thread) return;
      const key = `${id}:${thread.git.capture.originalBlobId}`;
      if (followed.has(key)) return;
      followed.add(key);
      follow(id);
    }

    function savePosition(id: string) {
      const stored = rows.row(id)?.payload;
      const thread = controller.thread(id);
      if (!projectId || !stored || !thread) return;
      const write = positions.stage(id, stored, mappedPosition(thread));
      if (write) void persistPosition(projectId, id, write);
    }

    async function persistPosition(
      project: string,
      id: string,
      write: PositionWrite
    ) {
      let succeeded = false;
      try {
        await unwrapCommand(
          commands.putReviewThread(project, id, {
            kind: "position",
            position: write.position,
          })
        );
        succeeded = true;
      } catch (error) {
        reportCurrent(error);
      } finally {
        const stored = rows.row(id)?.payload;
        if (current() && stored) {
          const next = positions.finish(id, stored, write, succeeded);
          if (next) void persistPosition(project, id, next);
        }
      }
    }

    const projectLookup = (async () => {
      const projects = await unwrapCommand(commands.getProjects());
      return projects.find(({ path }) => path === projectPath)?.project_id;
    })();

    async function catalogProject() {
      const project = await projectLookup;
      if (!project)
        throw new Error("Could not find the project for the discussion.");

      return project;
    }

    scope.current = {
      async saveLinks(id, update) {
        const project = await catalogProject();
        await unwrapCommand(commands.putReviewThread(project, id, update));
      },
      async delete(id) {
        const project = await catalogProject();
        await unwrapCommand(commands.tombstoneReviewThread(project, id));
        await retire(id);
      },
      reconcile(next, changed) {
        map(next);
        if (!changed) return;
        for (const thread of controller.getSnapshot().threads) {
          const row = rows.row(thread.id);
          if (row && thread.status.kind === "unreadable") observe(row);
        }
      },
      noteWriter() {
        return async (id) => {
          try {
            const project = await projectLookup;
            if (!project)
              throw new Error(
                "Could not find the project for the outdated discussion note."
              );
            await unwrapCommand(
              commands.putReviewThread(project, id, { kind: "outdated_note" })
            );
          } catch (error) {
            reportCurrent(error);
          }
        };
      },
    };

    async function apply(row: ReviewThread) {
      const id = row.threadId;
      if (rows.isDeleted(id) || row.payload.parentChatId !== parent) return;
      const previous = rows.row(id);
      const previousThread = controller.thread(id);
      const threadBinding = {
        ...binding,
        worktreePath: previousThread?.anchor.fullFile?.checkout ?? worktreePath,
      };
      if (
        previous &&
        (previous.revision > row.revision ||
          (previous.revision === row.revision &&
            samePosition(previous.payload, row.payload) &&
            previous.payload.outdatedNoted === row.payload.outdatedNoted &&
            // A new link keeps the revision until it is acknowledged.
            sameLinks(savedLinks(previous.payload), savedLinks(row.payload)) &&
            previous.checkoutPath === row.checkoutPath &&
            previousThread &&
            previousThread.status.kind !== "unreadable"))
      ) {
        const session = findDiscussionSession(
          Object.values(useChatStore.getState().sessions),
          threadBinding,
          id
        );
        if (session && previousThread && !previousThread.sessionId)
          controller.sent(id, session.id, false);
        return;
      }
      const recaptured = !!previous && !sameCapture(previous, row);
      if (recaptured) snippets.delete(snippetKey(previous));
      const preservePending = !recaptured && positions.preservesProjection(id);
      positions.observe(id, row.payload);
      rows.set(row);
      const sessions = Object.values(useChatStore.getState().sessions);
      const record = await readSavedDiscussion(
        row,
        binding,
        sessions,
        snippets
      );
      if (!record || !current() || rows.row(id) !== row) return;
      const [restored] = placeWorktreeDiscussions([record], snapshot.current);
      const latest = controller.thread(id);
      // A late acknowledgment must not roll back the latest local mapping.
      const preserveProjection =
        latest &&
        latest.status.kind !== "unreadable" &&
        !record.readError &&
        !recaptured &&
        (preservePending ||
          (previous && samePosition(previous.payload, row.payload)));
      controller.restore([
        preserveProjection
          ? { ...restored, anchor: latest.anchor, status: latest.status }
          : restored,
      ]);
      return (
        !record.readError &&
        (!previous || recaptured || latest?.status.kind === "unreadable")
      );
    }

    function observe(row: ReviewThread) {
      void apply(row)
        .then((needsMapping) => {
          if (needsMapping && current())
            map(snapshot.current, new Set([row.threadId]));
        })
        .catch(reportCurrent);
    }

    async function refresh() {
      if (!projectId) return;
      const request = ++refreshVersion;
      const started = rows.checkpoint();
      const saved = await unwrapCommand(commands.listReviewThreads(projectId));
      if (!current() || refreshVersion !== request) return;
      const restored = await Promise.all(
        saved
          .filter(({ threadId }) => rows.includesSnapshotRow(threadId, started))
          .map(async (row) => {
            try {
              return (await apply(row)) ? row.threadId : null;
            } catch (error) {
              reportCurrent(error);
              return null;
            }
          })
      );
      if (current() && refreshVersion === request) {
        map(snapshot.current, new Set(restored.filter((id) => id !== null)));
      }
    }

    function retire(id: string) {
      const pending = retiring.get(id) ?? removeDiscussion(id);
      retiring.set(id, pending);

      return pending;
    }

    async function removeDiscussion(id: string) {
      const row = rows.row(id);
      if (row) snippets.delete(snippetKey(row));
      rows.delete(id);
      positions.remove(id);

      const removed = controller.remove(id);
      const threadBinding = {
        ...binding,
        worktreePath: removed?.anchor.fullFile?.checkout ?? worktreePath,
      };
      const sessions = Object.values(useChatStore.getState().sessions).filter(
        (session) => matchesDiscussion(session, threadBinding, id)
      );

      await Promise.all(sessions.map(deleteSession));
    }

    const stopListening = () => {
      listening = false;
      release.splice(0).forEach((unlisten) => {
        try {
          unlisten();
        } catch (error) {
          reportCurrent(error);
        }
      });
    };
    const register = async (subscription: Promise<() => void>) => {
      const unlisten = await subscription;
      if (current() && listening) release.push(unlisten);
      else unlisten();
    };

    void (async () => {
      projectId = await projectLookup;
      if (!current()) return;
      if (!projectId) return;
      try {
        await Promise.all([
          register(
            events.reviewThreadChanged.listen(({ payload }) => {
              if (!current() || !listening || payload.projectId !== projectId)
                return;
              if (
                payload.thread &&
                payload.thread.payload.parentChatId !== parent
              )
                return;
              if (payload.thread) {
                rows.recordEvent(payload.threadId);
                observe(payload.thread);
              } else void retire(payload.threadId).catch(reportCurrent);
            })
          ),
          register(
            events.localChatAnnotationEvent.listen(({ payload }) => {
              if (
                !current() ||
                !listening ||
                payload.annotation.kind !== "worktree_delta"
              )
                return;
              const thread = controller
                .getSnapshot()
                .threads.find(
                  ({ sessionId }) => sessionId === payload.session_id
                );
              if (thread) follow(thread.id);
            })
          ),
          register(
            events.reviewThreadCatalogRecovered.listen(({ payload }) => {
              if (
                current() &&
                listening &&
                indexLoaded &&
                payload.projectId === projectId
              )
                void refresh().catch(reportCurrent);
            })
          ),
        ]);
      } catch (error) {
        stopListening();
        reportCurrent(error);
      }
      if (!current()) return;
      // Hydration can emit recovery. The initial listing below includes it.
      await restoreDiscussions(
        current,
        (session) =>
          matchesDiscussion(session, {
            ...binding,
            worktreePath: session.discussion?.worktreePath ?? worktreePath,
          }) && !rows.isDeleted(session.discussion.reviewThreadId)
      );
      indexLoaded = true;
      if (current()) await refresh();
    })().catch(reportCurrent);

    return () => {
      disposed = true;
      scope.current = null;
      stopListening();
    };
  }, [
    controller,
    generation,
    parentChatId,
    projectPath,
    report,
    reportMapping,
    worktreePath,
  ]);

  const mapSnapshot = useCallback((next: WorktreeSnapshot) => {
    const changed = snapshot.current !== next;
    snapshot.current = next;
    scope.current?.reconcile(next, changed);
  }, []);
  const noteWriter = useCallback(() => scope.current?.noteWriter(), []);
  const comparison = useCallback(() => snapshot.current?.comparison, []);
  const deleteDiscussion = useCallback(
    (id: string) => scope.current?.delete(id) ?? catalogClosed(),
    []
  );
  /** Saves links of a discussion (or removes one); rejects when that failed. */
  const saveLinks = useCallback(
    (
      id: string,
      change: { add: readonly DiscussionLink[] } | { remove: DiscussionLink }
    ) =>
      scope.current?.saveLinks(
        id,
        "add" in change
          ? { kind: "add_links", links: change.add.map(wireLink) }
          : { kind: "remove_link", link: wireLink(change.remove) }
      ) ?? catalogClosed(),
    []
  );
  return { mapSnapshot, noteWriter, comparison, saveLinks, deleteDiscussion };
}

function catalogClosed() {
  return Promise.reject(new Error("The discussion catalog is not open."));
}

async function deleteSession({ id, backendSessionId }: ChatSession) {
  const store = useChatStore.getState();

  try {
    await stopProcess(backendSessionId);
    store.setBackendSessionId(id, null);
  } finally {
    await store.deleteLocalSession(id, (session) =>
      stopProcess(session.backendSessionId)
    );
  }
}

async function stopProcess(backendSessionId: string | null | undefined) {
  if (!backendSessionId) return;

  const result = await commands.closeLocalChatSession(backendSessionId);

  if (result.status === "error" && !("SessionNotFound" in result.error))
    throw new Error("Could not stop the deleted discussion's process.");
}
