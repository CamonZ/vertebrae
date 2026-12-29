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
import { supportsInlineDiscussion, unwrapAnchor } from "./reviewAnchors";
import {
  SelectionDiscussions,
  isOutdated,
  type CodeSelection,
  type DiscussionLink,
} from "./selectionDiscussions";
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
  parentChatId?: string;
  projectPath?: string | null;
  harness: LocalChatHarnessKind;
  providerId?: string;
  modelId?: string | null;
  reasoningEffort?: string | null;
  speedTier?: string | null;
  personality?: string | null;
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
  onAttach,
  onAttachComment,
  onAttachGithub,
  githubThreads,
}: SelectionDiscussionProviderProps) {
  const state = useSyncExternalStore(controller.subscribe, controller.getSnapshot);

  const [readyWorktree, setReadyWorktree] = useState<string | null>(null);
  const [anchorError, setAnchorError] = useState<string | null>(null);
  const [mappingError, setMappingError] = useState<string | null>(null);
  // Presentation only: collapsing never touches a thread's session.
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(() => new Set());
  const [focusRequest, setFocusRequest] = useState<string | null>(null);
  const capabilityVersion = useRef(0);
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

  const callbacks = useRef({ onAttach, onAttachComment, onAttachGithub, githubThreads });
  callbacks.current = { onAttach, onAttachComment, onAttachGithub, githubThreads };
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
  const { remap, noteWriter, saveLinks, deleteDiscussion } =
    useSelectionDiscussionCatalog({
      controller,
      projectPath,
      parentChatId,
      worktreePath,
      report: reportCatalogError,
      reportMapping,
    });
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
      links: readonly DiscussionLink[] = []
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
          parentChatId,
          projectPath,
          worktreePath,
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
    [canAsk, canAskFullFile, controller, parentChatId, projectPath, reportCatalogError, send, worktreePath]
  );

  const reopen = useCallback(
    (id: string | null, options?: { focus?: boolean }) => {
      const thread = id ? controller.thread(id) : undefined;
      controller.reopen(id);
      setFocusRequest(id && options?.focus ? id : null);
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

  const github = useGithubDiscussionActions({
    controller,
    mounted,
    callbacks,
    githubThread,
    saveLinks,
    reportCatalogError,
  });

  // Only whether the chat takes comments matters here: callbacks are read via ref.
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
      reopen,
      send: (id, text) => { void send(id, text); },
      cancel,
      deleteDiscussion: (id) => deleteDiscussion(id).catch(reportCatalogError),
      filesChanged: remap,
      toggleCollapsed: (id) => {
        setCollapsed((current) => {
          const next = new Set(current);
          if (!next.delete(id)) next.add(id);
          return next;
        });
      },
      focusTaken: (id) => { setFocusRequest((current) => (current === id ? null : current)); },
      draft: (id) => controller.draft(id),
      setDraft: (id, draft) => { controller.setDraft(id, draft); },
      subscribeDrafts: controller.subscribeDrafts,
    }),
    [
      controller, send, cancel, deleteDiscussion, reportCatalogError, canAsk, canAskFullFile,
      inLine, reopen, github, canCommentToMain,
      remap, checkAvailability,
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
