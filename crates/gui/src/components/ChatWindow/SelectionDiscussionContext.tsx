import { useSelectionDiscussionCatalog } from "./useSelectionDiscussionCatalog";
import { useGithubDiscussionActions } from "./useGithubDiscussionActions";
import { useDiscussionModel } from "../../hooks/useDiscussionModel";
import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { commands, type GithubReviewThread, type LocalChatHarnessKind } from "../../bindings";
import type { DiscussionCommentOrigin, PendingGithubThreadComment } from "./assistantTextComments";
import { errorMessage } from "../../query/commandResult";
import { reviewLocation, supportsInlineDiscussion, unwrapAnchor } from "./reviewAnchors";
import {
  SelectionDiscussions,
  anchorsInChanges,
  isOutdated,
  type CodeSelection,
  type DiscussionLink,
} from "./selectionDiscussions";
import type { WorktreeSnapshot } from "../thread/toolChange/diffComments";
import type { CodeEntity } from "./codeEntity";
import {
  SelectionDiscussionModelContext,
  SelectionDiscussionContext,
  SelectionDiscussionActionsContext,
  SelectionDiscussionAnchorsContext,
  SelectionDiscussionSelectionContext,
  type DiscussionActions,
  type DiscussionValue,
} from "./selectionDiscussionState";
import {
  cancelDiscussionTurn,
  captureAndAskDiscussion,
  closeAllThreadProcesses,
  refreshDiscussionSession,
  sendDiscussionTurn,
  subscribeCloseInactiveProcesses,
} from "./selectionDiscussionProcess";

interface SelectionDiscussionProviderProps {
  children: ReactNode;
  /** The chat's controller (`useChatDiscussions`). */
  controller: SelectionDiscussions;
  worktreePath: string;
  /** The chat's last loaded review snapshot. Threads re-anchor against it even when closed. */
  snapshot: WorktreeSnapshot | null;
  parentChatId?: string;
  projectPath?: string | null;
  harness: LocalChatHarnessKind;
  providerId?: string;
  modelId?: string | null;
  reasoningEffort?: string | null;
  speedTier?: string | null;
  personality?: string | null;
  /** Show the chat's Changes, where an inline thread's anchor is. */
  onOpen(): void;
  onAttach(anchor: CodeSelection, outdated?: boolean, question?: string): void;
  onAttachComment?:
    | ((anchor: CodeSelection, outdated: boolean, body: string, origin: DiscussionCommentOrigin) => void)
    | undefined;
  /** Send to main chat for a GitHub thread's discussion. */
  onAttachGithub?(comment: PendingGithubThreadComment): void;
  /** The PR's review threads as last read (`useWorktreePr`). */
  githubThreads?: readonly GithubReviewThread[];
}

export function SelectionDiscussionProvider({
  children,
  controller,
  worktreePath,
  parentChatId,
  projectPath,
  harness,
  providerId,
  modelId,
  reasoningEffort,
  speedTier,
  personality,
  onOpen,
  onAttach,
  onAttachComment,
  onAttachGithub,
  githubThreads,
  snapshot,
}: SelectionDiscussionProviderProps) {
  const state = useSyncExternalStore(controller.subscribe, controller.getSnapshot);

  const [readyWorktree, setReadyWorktree] = useState<string | null>(null);
  const [anchorError, setAnchorError] = useState<string | null>(null);
  const [mappingError, setMappingError] = useState<string | null>(null);
  // Presentation only: collapsing never touches a thread's session.
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const [focusRequest, setFocusRequest] = useState<string | null>(null);
  const capabilityVersion = useRef(0);
  const snapshotRef = useRef<WorktreeSnapshot | null>(null);
  const capturing = useRef(false);
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const checkAvailability = useCallback(async () => {
    const version = ++capabilityVersion.current;
    if (!parentChatId || !worktreePath) return;
    let ready = false;
    try {
      await unwrapAnchor(commands.checkReviewAnchorWorktree(worktreePath));
      ready = true;
    } catch {
      // A non-Git folder and an unborn branch are normal capability states.
    }
    if (mounted.current && capabilityVersion.current === version) {
      setReadyWorktree(ready ? worktreePath : null);
    }
  }, [parentChatId, worktreePath]);

  useEffect(() => {
    void checkAvailability();
    const onFocus = () => void checkAvailability();
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
    };
  }, [checkAvailability]);

  const canAskFullFile = !!parentChatId && !!projectPath;
  const canAsk = canAskFullFile && readyWorktree === worktreePath;

  const mainSelection = { harness, providerId, modelId, reasoningEffort, speedTier, personality };
  const hasDiscussionContext = state.selection !== null || state.threads.length > 0;
  const model = useDiscussionModel(mainSelection, hasDiscussionContext);
  const { ready } = model;

  const callbacks = useRef({ onOpen, onAttach, onAttachComment, onAttachGithub, githubThreads });
  callbacks.current = { onOpen, onAttach, onAttachComment, onAttachGithub, githubThreads };
  const githubThread = useCallback(
    (id: string | null) =>
      id === null ? undefined : callbacks.current.githubThreads?.find((thread) => thread.id === id),
    []
  );

  // Only the active thread keeps an idle process; collapsed threads close once idle.
  useEffect(() => subscribeCloseInactiveProcesses(controller), [controller]);
  // A bound session keeps its conversation after the worktree closes.
  useEffect(() => () => { closeAllThreadProcesses(controller); }, [controller]);

  const reportCatalogError = useCallback((error: unknown) => {
    if (mounted.current) setAnchorError(errorMessage(error));
  }, []);
  const reportMapping = useCallback((error: unknown) => {
    setMappingError(error === null ? null : errorMessage(error));
  }, []);
  const { mapSnapshot, noteWriter, comparison, saveLinks, deleteDiscussion } =
    useSelectionDiscussionCatalog({
      controller,
      projectPath,
      parentChatId,
      worktreePath,
      report: reportCatalogError,
      reportMapping,
    });
  const reconcile = useCallback(
    (nextSnapshot: WorktreeSnapshot) => {
      const changed = snapshotRef.current !== nextSnapshot;
      snapshotRef.current = nextSnapshot;
      controller.reconcile(nextSnapshot);
      if (changed) void checkAvailability();
      mapSnapshot(nextSnapshot);
    },
    [checkAvailability, controller, mapSnapshot]
  );
  // Runs with the review snapshot so closing or never opening the side column still re-anchors.
  const reconcileRef = useRef(reconcile);
  reconcileRef.current = reconcile;
  useEffect(() => {
    if (snapshot) reconcileRef.current(snapshot);
  }, [snapshot]);

  const send = useCallback(
    (id: string, text: string, { queue = false } = {}) =>
      sendDiscussionTurn({
        controller,
        id,
        text,
        queue,
        parentChatId,
        projectPath,
        worktreePath,
        ready,
        githubThread,
        noteWriter,
        isMounted: () => mounted.current,
      }),
    [controller, ready, githubThread, noteWriter, parentChatId, projectPath, worktreePath]
  );

  const cancel = useCallback((id: string) => { cancelDiscussionTurn(controller, id); }, [controller]);

  const start = useCallback(
    async (
      anchor: CodeSelection,
      question?: string,
      links: readonly DiscussionLink[] = [],
      entity?: CodeEntity
    ): Promise<string | null> => {
      if (
        !(anchor.fullFile ? canAskFullFile : canAsk) ||
        !parentChatId ||
        !projectPath ||
        capturing.current ||
        !supportsInlineDiscussion(anchor)
      ) {
        return null;
      }
      capturing.current = true;
      setAnchorError(null);
      let id: string | null = null;
      try {
        id = await captureAndAskDiscussion({
          controller,
          anchor,
          links,
          entity,
          parentChatId,
          projectPath,
          worktreePath,
          comparison: comparison(),
          isMounted: () => mounted.current,
          reportError: reportCatalogError,
        });
      } finally {
        capturing.current = false;
      }
      if (!id) return null;
      if (question) {
        void send(id, question).catch((error: unknown) => {
          if (mounted.current) setAnchorError(errorMessage(error));
        });
      }
      return id;
    },
    [canAsk, canAskFullFile, comparison, controller, parentChatId, projectPath, reportCatalogError, send, worktreePath]
  );

  const reopen = useCallback(
    (id: string | null, options?: { focus?: boolean; inPlace?: boolean }) => {
      const thread = id ? controller.thread(id) : undefined;
      controller.reopen(id, !options?.inPlace);
      setFocusRequest(id && options?.focus ? id : null);
      if (!options?.inPlace && thread && anchorsInChanges(thread.anchor)) callbacks.current.onOpen();
      if (thread?.sessionId) refreshDiscussionSession(thread.sessionId);
    },
    [controller]
  );

  const latestStart = useRef(start);
  latestStart.current = start;
  const opening = useRef<Promise<void>>(Promise.resolve());

  const inLine = useCallback(
    <T,>(task: () => Promise<T>, fallback: T): Promise<T> => {
      const run = opening.current.then(task).catch((error: unknown) => {
        reportCatalogError(error);
        return fallback;
      });
      opening.current = run.then(() => undefined);
      return run;
    },
    [reportCatalogError]
  );

  const discussEntity = useCallback(
    (anchor: CodeSelection, entity: CodeEntity, { first, followUp }: { first: string; followUp: string }) => {
      const open = async () => {
        const existing = controller.threadFor(entity)?.id;
        const id = existing ?? (await latestStart.current(anchor, first, [], entity));
        if (!id || !mounted.current) return;
        reopen(id, { focus: true });
        if (existing) void send(id, followUp, { queue: true }).catch(reportCatalogError);
      };
      return inLine(open, undefined);
    },
    [controller, inLine, reopen, reportCatalogError, send]
  );

  const github = useGithubDiscussionActions({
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
    focus: setFocusRequest,
  });

  // Only whether the chat takes GitHub threads matters here: callbacks are read via ref.
  const canAttachGithub = !!onAttachGithub;
  const canCommentToMain = !!onAttachComment;
  const actions = useMemo<DiscussionActions>(
    () => ({
      canAsk,
      canAskFullFile,
      select: (anchor) => {
        controller.select(anchor);
        if (anchor) void checkAvailability();
      },
      discuss: (...args) => {
        const origin = document.activeElement;
        return inLine(async () => {
          const id = await latestStart.current(...args);
          if (!id) return false;
          const active = document.activeElement;
          if (active === origin || !active || active === document.body) setFocusRequest(id);
          return true;
        }, false);
      },
      discussEntity,
      ...github,
      attach: (...args) => { callbacks.current.onAttach(...args); },
      commentToMain: canCommentToMain
        ? (id, quote, body) => {
            const thread = controller.thread(id);
            if (!thread || thread.status.kind === "unreadable") return;
            callbacks.current.onAttachComment?.(thread.anchor, isOutdated(thread), body, {
              ...quote,
              quote: quote.quote.trim(),
              id,
            });
          }
        : undefined,
      // A worktree location names no chat; only tool-call ones do.
      locate: (anchor) =>
        anchor.home.kind === "worktree" && !anchor.fullFile
          ? reviewLocation(anchor, "", comparison())
          : null,
      canAttachGithub,
      reopen,
      send: (id, text) => { void send(id, text); },
      cancel,
      deleteDiscussion: (id) => deleteDiscussion(id).catch(reportCatalogError),
      reconcile,
      toggleCollapsed: (id) => {
        setCollapsed((current) => {
          const next = new Set(current);
          if (!next.delete(id)) next.add(id);
          return next;
        });
      },
      focusTaken: (id) => { setFocusRequest((current) => (current === id ? null : current)); },
      revealed: (nonce) => { controller.revealed(nonce); },
      revealGithub: (threadId) => {
        controller.revealGithub(threadId);
        callbacks.current.onOpen();
      },
      linkedTo: (threadId) => controller.linkedTo(threadId),
      draft: (id) => controller.draft(id),
      setDraft: (id, draft) => { controller.setDraft(id, draft); },
    }),
    [
      controller, send, cancel, deleteDiscussion, reportCatalogError, canAsk, canAskFullFile,
      inLine, discussEntity, reopen, github, comparison, canAttachGithub, canCommentToMain,
      reconcile, checkAvailability,
    ]
  );

  const unreadable = state.threads.find(
    ({ status, anchor }) => status.kind === "unreadable" && !anchor.fullFile?.turn
  )?.status;
  const readError = unreadable?.kind === "unreadable" ? unreadable.message : null;
  const value = useMemo<DiscussionValue>(
    () => ({
      ...state,
      ...actions,
      collapsed,
      focusRequest,
      projectPath: worktreePath,
      anchorError: anchorError ?? readError ?? mappingError,
    }),
    [state, actions, collapsed, focusRequest, worktreePath, anchorError, readError, mappingError]
  );

  return (
    <SelectionDiscussionModelContext.Provider value={model}>
      <SelectionDiscussionActionsContext.Provider value={actions}>
        <SelectionDiscussionAnchorsContext.Provider value={controller.getAnchors()}>
          <SelectionDiscussionSelectionContext.Provider value={state.selection}>
            <SelectionDiscussionContext.Provider value={value}>
              {children}
            </SelectionDiscussionContext.Provider>
          </SelectionDiscussionSelectionContext.Provider>
        </SelectionDiscussionAnchorsContext.Provider>
      </SelectionDiscussionActionsContext.Provider>
    </SelectionDiscussionModelContext.Provider>
  );
}
