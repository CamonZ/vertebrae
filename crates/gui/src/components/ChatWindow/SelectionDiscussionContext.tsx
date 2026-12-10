import { getProjectScopeGeneration } from "../../stores/projectSelection";
import { findDiscussionSession } from "./restoreSelectionDiscussions";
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
import {
  commands,
  type GithubReviewThread,
  type LocalChatHarnessKind,
} from "../../bindings";
import type {
  DiscussionCommentOrigin,
  PendingGithubThreadComment,
} from "./assistantTextComments";
import { githubDiscussionContext } from "./workspace/githubReview/githubDiscussion";
import { errorMessage } from "../../query/commandResult";
import {
  reviewLocation,
  reviewRange,
  supportsInlineDiscussion,
  unwrapAnchor,
} from "./reviewAnchors";
import {
  getLocalChatLifecycle,
  isLocalChatLifecycleBusy,
  useChatStore,
  type LocalChatLifecycle,
} from "../../stores/chatStore";
import {
  currentBackendSessionId,
  doCloseSession,
} from "../../hooks/useLocalChat";
import { deliverLocalChatTurn } from "../../hooks/localChatTurnDelivery";
import {
  SelectionDiscussions,
  anchorsInChanges,
  contextThreads,
  discussionTurn,
  isOutdated,
  wireLink,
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
}: {
  children: ReactNode;
  /** The chat's controller (`useChatDiscussions`). */
  controller: SelectionDiscussions;
  worktreePath: string;
  /**
   * The chat's last loaded review snapshot. Threads re-anchor against it
   * whether or not any discussion UI is mounted.
   */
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
    | ((
        anchor: CodeSelection,
        outdated: boolean,
        body: string,
        origin: DiscussionCommentOrigin
      ) => void)
    | undefined;
  /** Send to main chat for a GitHub thread's discussion. */
  onAttachGithub?(comment: PendingGithubThreadComment): void;
  /** The PR's review threads as last read (`useWorktreePr`). */
  githubThreads?: readonly GithubReviewThread[];
}) {
  const state = useSyncExternalStore(
    controller.subscribe,
    controller.getSnapshot
  );

  const [readyWorktree, setReadyWorktree] = useState<string | null>(null);
  const [anchorError, setAnchorError] = useState<string | null>(null);
  const [mappingError, setMappingError] = useState<string | null>(null);
  // Presentation only: collapsing never touches a thread's session.
  const [collapsed, setCollapsed] = useState<ReadonlySet<string>>(
    () => new Set()
  );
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
    return () => window.removeEventListener("focus", onFocus);
  }, [checkAvailability]);

  const canAskFullFile = !!parentChatId && !!projectPath;
  const canAsk = canAskFullFile && readyWorktree === worktreePath;

  const mainSelection = {
    harness,
    providerId,
    modelId,
    reasoningEffort,
    speedTier,
    personality,
  };
  const hasDiscussionContext =
    state.selection !== null || state.threads.length > 0;
  const model = useDiscussionModel(mainSelection, hasDiscussionContext);
  const { ready } = model;

  const callbacks = useRef({
    onOpen,
    onAttach,
    onAttachComment,
    onAttachGithub,
    githubThreads,
  });
  callbacks.current = {
    onOpen,
    onAttach,
    onAttachComment,
    onAttachGithub,
    githubThreads,
  };
  const githubThread = useCallback(
    (id: string | null) =>
      id === null
        ? undefined
        : callbacks.current.githubThreads?.find((thread) => thread.id === id),
    []
  );

  // Only the active thread keeps an idle process; a collapsed thread closes
  // it once its reply settles and resumes the conversation on the next ask.
  useEffect(() => {
    const closing = new Set<string>();
    const closeInactive = () => {
      const { sessions } = useChatStore.getState();
      const { threads, activeId } = controller.getSnapshot();

      for (const thread of threads) {
        const session = thread.sessionId && sessions[thread.sessionId];

        if (
          thread.id !== activeId &&
          session &&
          session.backendSessionId &&
          !session.queuedMessages?.length &&
          getLocalChatLifecycle(session) === "idle" &&
          !closing.has(session.backendSessionId)
        ) {
          // Closing writes to the store, which re-enters this subscription.
          const backendSessionId = session.backendSessionId;

          closing.add(backendSessionId);
          void closeProcess(session.id, backendSessionId).finally(() =>
            closing.delete(backendSessionId)
          );
        }
      }
    };
    const unsubscribe = [
      controller.subscribe(closeInactive),
      useChatStore.subscribe(closeInactive),
    ];

    closeInactive();
    return () => unsubscribe.forEach((unsubscribe) => unsubscribe());
  }, [controller]);

  // A bound session keeps its conversation after the worktree closes.
  useEffect(
    () => () => {
      const store = useChatStore.getState();

      for (const thread of controller.getSnapshot().threads) {
        const session = thread.sessionId && store.sessions[thread.sessionId];
        if (!session) continue;

        if (session.backendSessionId)
          void closeProcess(session.id, session.backendSessionId);
      }
    },
    [controller]
  );

  const reportCatalogError = useCallback((error: unknown) => {
    if (mounted.current) setAnchorError(errorMessage(error));
  }, []);
  const reportMapping = useCallback((error: unknown | null) => {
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
    (snapshot: WorktreeSnapshot) => {
      const changed = snapshotRef.current !== snapshot;
      snapshotRef.current = snapshot;
      controller.reconcile(snapshot);
      if (changed) void checkAvailability();
      mapSnapshot(snapshot);
    },
    [checkAvailability, controller, mapSnapshot]
  );
  // Runs with the review snapshot rather than re-reading files per thread.
  // Owned here, not by a rendering component, so closing or never opening
  // the side column does not stop re-anchoring (db5160ff).
  const reconcileRef = useRef(reconcile);
  reconcileRef.current = reconcile;
  useEffect(() => {
    if (snapshot) reconcileRef.current(snapshot);
  }, [snapshot]);

  const send = useCallback(
    async (id: string, text: string, { queue = false } = {}) => {
      const question = text.trim();
      if (!question || !parentChatId || !projectPath) return;

      // Snapshot the selected provider/model before any asynchronous setup.
      const choice = await ready();
      const thread = controller.thread(id);
      if (
        choice.error !== null ||
        !thread ||
        thread.status.kind === "unreadable"
      )
        return;

      const checkout = thread.anchor.fullFile?.checkout ?? worktreePath;
      const store = useChatStore.getState();
      const session =
        (thread.sessionId ? store.sessions[thread.sessionId] : undefined) ??
        findDiscussionSession(
          Object.values(store.sessions),
          { projectPath, parentChatId, worktreePath: checkout },
          id
        );
      const lifecycle = session && getLocalChatLifecycle(session);
      const answering =
        !!session?.activeTurn ||
        (!!lifecycle && ANSWERING_LIFECYCLES.includes(lifecycle));
      const stopping = session?.activeTurn?.phase === "stopping";

      if (answering && (!queue || stopping)) return;
      if (!answering && lifecycle && isLocalChatLifecycleBusy(lifecycle))
        return;

      const github = contextThreads(thread).flatMap((threadId) => {
        const read = githubThread(threadId);
        return read ? [githubDiscussionContext(read)] : [];
      });
      const userMessage = {
        kind: "user" as const,
        text: question,
        timestamp: new Date().toISOString(),
      };

      if (session && answering) {
        const turn = discussionTurn(thread, true, question, github);

        controller.sent(id, session.id, turn.notesOutdated);
        store.enqueueQueuedMessage(session.id, turn.payload);
        store.addMessage(session.id, userMessage);
        return;
      }

      const sameProvider =
        session?.harness === choice.harness &&
        (session.providerId ?? null) === (choice.providerId ?? null);
      const applyChoice = !session || sameProvider;
      const sessionId =
        session?.id ??
        store.openDiscussionSession({
          harness: choice.harness,
          providerId: choice.providerId,
          projectPath,
          discussionBinding: {
            parentChatId,
            reviewThreadId: id,
            worktreePath: checkout,
          },
        });
      if (applyChoice) {
        store.setSessionSelectedModel(sessionId, choice.modelId);
        store.setSessionReasoningEffort(sessionId, choice.reasoningEffort);
        store.setSessionSpeedTier(sessionId, choice.speedTier);
        store.setSessionPersonality(sessionId, choice.personality);
      }

      const continues =
        !!session && (!!session.backendSessionId || !!session.providerResumeId);
      const turn = discussionTurn(thread, continues, question, github);

      controller.sent(id, sessionId, false);
      const writer = noteWriter();
      store.addMessage(sessionId, userMessage);
      const delivered = await deliverLocalChatTurn(sessionId, turn.payload);
      if (delivered && turn.notesOutdated) {
        if (mounted.current && controller.thread(id))
          controller.sent(id, sessionId, true);
        void writer?.(id);
      }

      // Cancelled while the process started: stop its turn now it exists.
      const started = useChatStore.getState().sessions[sessionId];
      if (started?.activeTurn?.phase === "stopping" && started.backendSessionId)
        void interrupt(sessionId, started.backendSessionId);
    },
    [
      controller,
      ready,
      githubThread,
      noteWriter,
      parentChatId,
      projectPath,
      worktreePath,
    ]
  );

  const cancel = useCallback(
    (id: string) => {
      const sessionId = controller.thread(id)?.sessionId;
      const store = useChatStore.getState();
      const session = sessionId ? store.sessions[sessionId] : undefined;
      if (!session || !store.markActiveTurnStopping(session.id)) return;

      // A process still starting is interrupted once its creation returns.
      const lifecycle = getLocalChatLifecycle(session);
      if (lifecycle === "starting" || lifecycle === "resuming") return;
      if (session.backendSessionId)
        void interrupt(session.id, session.backendSessionId);
    },
    [controller]
  );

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
      )
        return null;
      capturing.current = true;
      setAnchorError(null);
      const id = crypto.randomUUID();
      const generation = getProjectScopeGeneration();
      const wired = links.map(wireLink);
      try {
        const capture = await unwrapAnchor(
          commands.captureReviewAnchor({
            worktree: anchor.fullFile?.checkout ?? worktreePath,
            threadId: id,
            location: reviewLocation(anchor, parentChatId, comparison()),
            range: reviewRange(anchor),
            subject: entity
              ? { kind: "code_entity", selectedText: anchor.code, entity }
              : { kind: "selection", selectedText: anchor.code },
            parent: { chatId: parentChatId, projectPath },
            ...(links.length > 0 && { links: wired }),
          })
        );
        if (!mounted.current || generation !== getProjectScopeGeneration())
          return null;
        controller.ask(anchor, id, capture, wired, entity);
      } catch (error) {
        if (generation === getProjectScopeGeneration())
          reportCatalogError(error);
        return null;
      } finally {
        capturing.current = false;
      }
      if (question) {
        void send(id, question).catch((error: unknown) => {
          if (mounted.current) setAnchorError(errorMessage(error));
        });
      }
      return id;
    },
    [
      canAsk,
      canAskFullFile,
      comparison,
      controller,
      parentChatId,
      projectPath,
      reportCatalogError,
      send,
      worktreePath,
    ]
  );

  const reopen = useCallback(
    (id: string | null, options?: { focus?: boolean; inPlace?: boolean }) => {
      const thread = id ? controller.thread(id) : undefined;
      controller.reopen(id, !options?.inPlace);
      setFocusRequest(id && options?.focus ? id : null);

      if (!options?.inPlace && thread && anchorsInChanges(thread.anchor))
        callbacks.current.onOpen();
      if (thread?.sessionId) {
        const store = useChatStore.getState();
        const session = store.sessions[thread.sessionId];
        if (session && !session.backendSessionId && !session.messages.length)
          store.refreshProviderThreadSession(session.id);
      }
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
    (
      anchor: CodeSelection,
      entity: CodeEntity,
      { first, followUp }: { first: string; followUp: string }
    ) => {
      const open = async () => {
        const existing = controller.threadFor(entity)?.id;
        const id =
          existing ?? (await latestStart.current(anchor, first, [], entity));

        if (!id || !mounted.current) return;

        reopen(id, { focus: true });

        if (existing)
          void send(id, followUp, { queue: true }).catch(reportCatalogError);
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

  // Only whether the chat takes GitHub threads matters here: its callback
  // is a new function each render and is read through `callbacks`.
  const canAttachGithub = !!onAttachGithub;
  const canCommentToMain = !!onAttachComment;
  const actions = useMemo<DiscussionActions>(() => {
    return {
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
          if (active === origin || !active || active === document.body)
            setFocusRequest(id);
          return true;
        }, false);
      },
      discussEntity,
      ...github,
      attach: (...args) => callbacks.current.onAttach(...args),
      commentToMain: canCommentToMain
        ? (id, quote, body) => {
            const thread = controller.thread(id);
            if (!thread || thread.status.kind === "unreadable") return;

            callbacks.current.onAttachComment?.(
              thread.anchor,
              isOutdated(thread),
              body,
              { ...quote, quote: quote.quote.trim(), id }
            );
          }
        : undefined,
      // A worktree location names no chat; only tool-call ones do.
      locate: (anchor) =>
        anchor.home.kind === "worktree" && !anchor.fullFile
          ? reviewLocation(anchor, "", comparison())
          : null,
      canAttachGithub,
      reopen,
      send: (id, text) => {
        void send(id, text);
      },
      cancel,
      deleteDiscussion: (id) => deleteDiscussion(id).catch(reportCatalogError),
      reconcile,
      toggleCollapsed: (id) =>
        setCollapsed((current) => {
          const next = new Set(current);
          if (!next.delete(id)) next.add(id);
          return next;
        }),
      focusTaken: (id) =>
        setFocusRequest((current) => (current === id ? null : current)),
      revealed: (nonce) => controller.revealed(nonce),
      revealGithub: (threadId) => {
        controller.revealGithub(threadId);
        callbacks.current.onOpen();
      },
      linkedTo: (threadId) => controller.linkedTo(threadId),
      draft: (id) => controller.draft(id),
      setDraft: (id, draft) => controller.setDraft(id, draft),
    };
  }, [
    controller,
    send,
    cancel,
    deleteDiscussion,
    reportCatalogError,
    canAsk,
    canAskFullFile,
    inLine,
    discussEntity,
    reopen,
    github,
    comparison,
    canAttachGithub,
    canCommentToMain,
    reconcile,
    checkAvailability,
  ]);

  const unreadable = state.threads.find(
    ({ status, anchor }) =>
      status.kind === "unreadable" && !anchor.fullFile?.turn
  )?.status;
  const readError =
    unreadable?.kind === "unreadable" ? unreadable.message : null;
  const value = useMemo<DiscussionValue>(
    () => ({
      ...state,
      ...actions,
      collapsed,
      focusRequest,
      projectPath: worktreePath,
      anchorError: anchorError ?? readError ?? mappingError,
    }),
    [
      state,
      actions,
      collapsed,
      focusRequest,
      worktreePath,
      anchorError,
      readError,
      mappingError,
    ]
  );

  return (
    <SelectionDiscussionModelContext.Provider value={model}>
      <SelectionDiscussionActionsContext.Provider value={actions}>
        <SelectionDiscussionAnchorsContext.Provider
          value={controller.getAnchors()}
        >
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

const ANSWERING_LIFECYCLES: readonly LocalChatLifecycle[] = [
  "starting",
  "resuming",
  "sending",
  "streaming",
];

/** Interrupt the in-flight turn; the process and conversation stay live. */
async function interrupt(sessionId: string, backendSessionId: string) {
  const turn = useChatStore.getState().sessions[sessionId]?.activeTurn;
  const result = await commands
    .interruptLocalChatTurn(backendSessionId, turn?.turnId ?? null)
    .catch(() => null);

  if (result?.status !== "ok" && turn)
    useChatStore.getState().restoreActiveTurn(sessionId, turn.localId);
}

/** Close an idle process, keeping the session so the next ask resumes it. */
function closeProcess(sessionId: string, backendSessionId: string) {
  const store = useChatStore.getState();

  return doCloseSession(backendSessionId, sessionId, {
    markSessionClosed: (id) => store.setSessionLifecycle(id, "idle"),
    setSessionLifecycle: store.setSessionLifecycle,
    setBackendSessionId: store.setBackendSessionId,
    getBackendSessionId: currentBackendSessionId,
    clearStreamingAssistant: store.clearStreamingAssistant,
    settleActiveTurn: store.settleActiveTurn,
  });
}
