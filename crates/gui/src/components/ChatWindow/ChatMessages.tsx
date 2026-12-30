import { restoreRow, visibleRow } from "./historyAnchor";
import type { Direction } from "../../chat/historyWindow";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { awaitsAnswer } from "../../utils/localChatActivity";
import { withFileReferenceReplyIds } from "../../utils/fileReferenceReplyIds";
import { LiveAssistantText } from "./LiveAssistantText";
import { liveAssistantKey } from "../../chat/liveAssistantMessages";
import { ChatSessionContext } from "../thread/toolChange/ChatSessionContext";
import { TurnLiveContext } from "../thread/toolActivity/TurnLiveContext";
import { preloadDiffRenderer } from "../thread/toolChange/useWorktreeDelta";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import type { LocalChatGateBinding } from "../../bindings";
import {
  useChatStore,
  type ChatCompactionSummary,
  type ChatMessage,
  type StreamingAssistantMessage,
} from "../../stores/chatStore";
import { EventLog, Thread, type ThreadModel } from "../thread";
import { chatMessagesToThread } from "./chatMessagesToThread";
import { PermissionRequestTurn } from "./PermissionRequestTurn";
import { UserQuestionTurn } from "./UserQuestionTurn";
import { ThinkingIndicator } from "./ThinkingIndicator";
import { VtbEntityCopyProvider } from "../shared/VtbEntityLink";
import { ConversationVtbEntityScopeProvider } from "../shared/vtbEntityScope";
import { MarkdownProjectRootProvider } from "../shared/MarkdownContent";
import { CHAT_HELP_SHORTCUT, presentChatShortcut, type ChatShortcutDefinition } from "./chatShortcuts";
import {
  TRANSCRIPT_COMMENTS_ATTRIBUTE,
  type PendingTextComment,
  type TextSelectionAnchor,
} from "./assistantTextComments";
import { TranscriptCommentMarks } from "./TranscriptCommentMarks";
import { useProjectRoots } from "./useProjectRoots";
import { useScrollFollow } from "./useScrollFollow";
import { useTranscriptWindow } from "./useTranscriptWindow";
import { restoreChatScroll, saveChatScroll, savedChatRow } from "../../stores/uiSelectors";
import { hasInlineScrollFollow } from "./useInlineScrollFollow";
import { useTranscriptComments } from "./useTranscriptComments";
import { focusPaneComposer } from "./chatAreas";
import { paneAttributes, paneEntry } from "../../panes/paneAttributes";
import "./chatComments.css";
import "./transcriptCursor.css";

const LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT = "local-chat-scroll-to-spawn";
const HISTORY_LOAD_THRESHOLD_PX = 240;
const NO_TEXT_COMMENTS: readonly PendingTextComment[] = [];
const NO_COMMENT_NUMBERS: ReadonlyMap<string, number> = new Map();

function nearBottom(viewport: HTMLElement) {
  return viewport.scrollHeight - viewport.scrollTop - viewport.clientHeight <= HISTORY_LOAD_THRESHOLD_PX;
}

export function ChatEmptyState({
  notice,
  chatHelpShortcut = CHAT_HELP_SHORTCUT,
}: {
  notice?: ReactNode;
  chatHelpShortcut?: ChatShortcutDefinition | null;
}) {
  const shortcut = presentChatShortcut(chatHelpShortcut);
  return (
    <div className="flex h-full flex-col items-center justify-center text-center" data-testid="chat-empty-state">
      <div className="mb-4 flex h-12 w-12 items-center justify-center rounded-full bg-[var(--color-fg)]/8" data-chat-icon-tone="grayscale" data-testid="chat-empty-state-icon">
        <svg className="h-6 w-6 text-[var(--color-fg-mute)]" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
          <path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M8 12h.01M12 12h.01M16 12h.01M21 12c0 4.418-4.03 8-9 8a9.863 9.863 0 01-4.255-.949L3 20l1.395-3.72C3.512 15.042 3 13.574 3 12c0-4.418 3.582-8 9-8s9 3.582 9 8z" />
        </svg>
      </div>
      {notice ?? (
        <>
          <p className="text-content text-[var(--color-fg-soft)]">Create, edit, and delete tasks, steps, and workflows</p>
          <p className="mt-1 text-secondary text-[var(--color-fg-mute)]">Or run a task through a workflow</p>
          {shortcut ? (
            <p className="mt-3 text-secondary text-[var(--color-fg-mute)]" data-testid="chat-help-shortcut-hint" aria-label={`Press ${shortcut.ariaLabel} to show keyboard shortcuts`}>
              Press {shortcut.keys.map((key) => <kbd key={key}>{key}</kbd>)} for chat help
            </p>
          ) : (
            <p className="mt-3 text-secondary text-[var(--color-fg-mute)]" data-testid="chat-help-shortcut-fallback">
              Use the chat panel&apos;s keyboard shortcuts for help
            </p>
          )}
        </>
      )}
    </div>
  );
}

type ChatRenderItem =
  | { kind: "thread"; key: string; thread: ThreadModel }
  | { kind: "permission"; key: string; message: Extract<ChatMessage, { kind: "permission_request" }> }
  | { kind: "user_question"; key: string; message: Extract<ChatMessage, { kind: "user_question" }> };

function buildChatRenderItems(
  sessionId: string,
  messages: readonly ChatMessage[],
  assistantLabel: string,
  gate: LocalChatGateBinding | null | undefined,
  expandedToolIds: ReadonlySet<string>,
  onToggleTool: (toolId: string) => void
): ChatRenderItem[] {
  const items: ChatRenderItem[] = [];
  let segment: ChatMessage[] = [];
  let segmentSeq = 0;

  const flushSegment = () => {
    if (segment.length === 0) return;
    const thread = chatMessagesToThread(segment, { assistantLabel, gate: gate ?? null, expanded: expandedToolIds, onToggleTool });
    const liveSlots = new Map<string, Extract<ChatMessage, { kind: "assistant" }>[]>();
    for (const m of segment) {
      if (m.kind !== "assistant" || !m.itemId || m.parentToolUseId || (m.lifecycle ?? (m.isPartial ? "streaming" : "completed")) !== "streaming")
        continue;
      const slots = liveSlots.get(m.itemId) ?? [];
      slots.push(m);
      liveSlots.set(m.itemId, slots);
    }
    for (const turn of thread.turns)
      for (const row of turn.messages) {
        if (row.type !== "agent" || !row.itemId || (row.lifecycle ?? (row.streaming ? "streaming" : "completed")) !== "streaming")
          continue;
        const slot = liveSlots.get(row.itemId)?.shift();
        if (slot) row.prose = <LiveAssistantText sessionId={sessionId} liveKey={liveAssistantKey(slot)} fallback={slot.text} />;
      }
    items.push({ kind: "thread", key: `thread-${String(segmentSeq++)}`, thread });
    segment = [];
  };

  withFileReferenceReplyIds(messages).forEach((message, index) => {
    if (message.kind === "permission_request") {
      flushSegment();
      items.push({ kind: "permission", key: message.requestId ?? `permission-${String(index)}`, message });
      return;
    }
    if (message.kind === "user_question") {
      flushSegment();
      items.push({ kind: "user_question", key: message.requestId, message });
      return;
    }
    segment.push(message);
  });

  flushSegment();
  return items;
}

function BareThread({
  sessionId,
  thread,
  registerRef,
}: {
  sessionId: string;
  thread: ThreadModel;
  registerRef?: (id: string, element: HTMLElement | null) => void;
}) {
  return (
    <ChatSessionContext.Provider value={sessionId}>
      <EventLog mode="bare">
        <Thread thread={thread} depth={0} mode="bare" reveal="shallow" showHead={false} interactive {...(registerRef ? { registerRef } : {})} />
      </EventLog>
    </ChatSessionContext.Provider>
  );
}

const HistoricalChatItems = memo(function HistoricalChatItems({
  items,
  sessionId,
  assistantLabel,
  isActive,
  registerRef,
  resolveUserQuestion,
  markUserQuestionUnavailable,
}: {
  items: readonly ChatRenderItem[];
  sessionId: string;
  assistantLabel: string;
  isActive: boolean;
  registerRef?: (id: string, element: HTMLElement | null) => void;
  resolveUserQuestion: (sessionId: string, requestId: string, answers?: Record<string, string>) => void;
  markUserQuestionUnavailable: (sessionId: string, requestId: string) => void;
}) {
  return items.map((item) =>
    item.kind === "thread" ? (
      <BareThread key={item.key} sessionId={sessionId} thread={item.thread} {...(registerRef ? { registerRef } : {})} />
    ) : item.kind === "permission" ? (
      <PermissionRequestTurn
        key={item.key}
        message={item.message}
        onSettled={(requestId, status) => { useChatStore.getState().setPermissionRequestStatus(sessionId, requestId, status); }}
      />
    ) : (
      <UserQuestionTurn
        key={item.key}
        message={item.message}
        agentName={assistantLabel}
        sessionAvailable={isActive}
        onResolved={(requestId, answers) => { resolveUserQuestion(sessionId, requestId, answers); }}
        onUnavailable={(requestId) => { markUserQuestionUnavailable(sessionId, requestId); }}
      />
    )
  );
});

/** The transcript's items, with the tool rows the user expanded. */
function useChatRenderItems(
  sessionId: string,
  messages: readonly ChatMessage[],
  assistantLabel: string,
  gate?: LocalChatGateBinding | null
) {
  const [expandedToolIds, setExpandedToolIds] = useState<ReadonlySet<string>>(() => new Set());
  const toggleTool = useCallback((toolId: string) => {
    setExpandedToolIds((current) => {
      const next = new Set(current);
      if (next.has(toolId)) next.delete(toolId);
      else next.add(toolId);
      return next;
    });
  }, []);
  return useMemo(
    () => buildChatRenderItems(sessionId, messages, assistantLabel, gate, expandedToolIds, toggleTool),
    [sessionId, assistantLabel, gate, expandedToolIds, messages, toggleTool]
  );
}

interface TranscriptProps {
  sessionId: string;
  messages: readonly ChatMessage[];
  assistantLabel: string;
  isActive: boolean;
  turnLive?: boolean;
  streamingAssistant: StreamingAssistantMessage | null;
  registerRef?: (id: string, element: HTMLElement | null) => void;
}

export function ChatTranscript(props: TranscriptProps) {
  const items = useChatRenderItems(props.sessionId, props.messages, props.assistantLabel);
  return <TranscriptItems {...props} items={items} />;
}

function TranscriptItems({
  items,
  sessionId,
  messages,
  assistantLabel,
  isActive,
  turnLive = true,
  streamingAssistant,
  registerRef,
}: TranscriptProps & { items: readonly ChatRenderItem[] }) {
  const resolveUserQuestion = useChatStore((s) => s.resolveUserQuestion);
  const markUserQuestionUnavailable = useChatStore((s) => s.markUserQuestionUnavailable);
  const streamingTail = useMemo(() => {
    if (!streamingAssistant) return null;
    const last = messages.at(-1);
    if (last?.kind === "assistant" && last.isPartial && !last.parentToolUseId && last.text === streamingAssistant.text)
      return null;
    return chatMessagesToThread(
      [{
        kind: "assistant",
        text: streamingAssistant.text,
        timestamp: streamingAssistant.timestamp,
        isPartial: true,
        lifecycle: "streaming",
        ...(streamingAssistant.itemId ? { itemId: streamingAssistant.itemId } : {}),
      }],
      { assistantLabel }
    );
  }, [assistantLabel, messages, streamingAssistant]);

  return (
    <TurnLiveContext.Provider value={turnLive}>
      <HistoricalChatItems
        items={items}
        sessionId={sessionId}
        assistantLabel={assistantLabel}
        isActive={isActive}
        {...(registerRef ? { registerRef } : {})}
        resolveUserQuestion={resolveUserQuestion}
        markUserQuestionUnavailable={markUserQuestionUnavailable}
      />
      {streamingTail && (
        <div data-testid="chat-streaming-tail">
          <BareThread sessionId={sessionId} thread={streamingTail} />
        </div>
      )}
    </TurnLiveContext.Provider>
  );
}

interface ChatMessagesProps {
  sessionId: string;
  projectPath?: string | null;
  messages: readonly ChatMessage[];
  assistantLabel: string;
  gate?: LocalChatGateBinding | null;
  isEmpty: boolean;
  isActive: boolean;
  isVisible?: boolean;
  notice?: ReactNode;
  isWaiting: boolean;
  activityLabel?: string | null;
  compactionSummary?: ChatCompactionSummary | null;
  streamingAssistant: StreamingAssistantMessage | null;
  isLoadingInitialHistory?: boolean;
  hasOlderMessages?: boolean;
  newer?: boolean;
  direction?: Direction;
  isLoadingOlderMessages?: boolean;
  replayError?: string | null;
  onLoadOlderMessages?: () => Promise<boolean>;
  onAddComment?: (anchor: TextSelectionAnchor, body: string) => void;
  textComments?: readonly PendingTextComment[];
  activeCommentId?: string | null;
  commentNumbers?: ReadonlyMap<string, number>;
  onOpenComment?: (id: string) => void;
  footer?: ReactNode;
}

export function ChatMessages({
  sessionId,
  projectPath,
  messages,
  assistantLabel,
  gate,
  isEmpty,
  isActive,
  isVisible = true,
  notice,
  isWaiting,
  activityLabel,
  compactionSummary,
  streamingAssistant,
  isLoadingInitialHistory = false,
  hasOlderMessages = false,
  newer = false,
  direction = "older",
  isLoadingOlderMessages = false,
  replayError = null,
  onLoadOlderMessages,
  onAddComment = () => undefined,
  textComments = NO_TEXT_COMMENTS,
  activeCommentId = null,
  commentNumbers = NO_COMMENT_NUMBERS,
  onOpenComment,
  footer = null,
}: ChatMessagesProps) {
  const loadNewer = useChatStore((s) => s.loadNewerReplayMessages);
  const jumpToLatest = useChatStore((s) => s.jumpToLatest);
  const retryHistory = useChatStore((s) => s.refreshProviderThreadSession);
  const thinkingIndicatorStyle = usePreferencesStore((s) => s.thinkingIndicatorStyle);
  const messagesContainerRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const cursorOverlayRef = useRef<HTMLDivElement>(null);
  const { cursor, trackSelection, overlays: commentOverlays } = useTranscriptComments({
    viewportRef: messagesContainerRef,
    contentRef,
    overlayRef: cursorOverlayRef,
    resetKey: sessionId,
    onExit: () => {
      const transcript = messagesContainerRef.current;
      if (!focusPaneComposer(transcript)) transcript?.blur();
    },
    onAddComment,
  });

  const loadingStatusRef = useRef<HTMLDivElement>(null);
  const historyHeight = useCallback(
    (viewport: HTMLElement) => viewport.scrollHeight - (loadingStatusRef.current?.offsetHeight ?? 0),
    []
  );
  const loadingOlderRef = useRef(isLoadingOlderMessages);
  loadingOlderRef.current = isLoadingOlderMessages;
  const latestMessagesRef = useRef(messages);
  latestMessagesRef.current = messages;
  const prependAnchorRef = useRef<{
    messages: readonly ChatMessage[];
    scrollHeight: number;
    scrollTop: number;
    row: ReturnType<typeof visibleRow>;
    direction: Direction;
  } | null>(null);
  const restoring = useRef(false);
  const messageRefs = useRef(new Map<string, HTMLElement>());

  const belowHiddenRef = useRef(false);

  const blockBottomFollow = useCallback(
    (viewport: HTMLElement) =>
      activeCommentId !== null || belowHiddenRef.current || !!prependAnchorRef.current || hasInlineScrollFollow(viewport),
    [activeCommentId]
  );
  const {
    schedule: scheduleBottomFollow,
    follow: followNow,
    reset: resetBottomFollow,
    following: keepAtBottomRef,
    lastTop: lastScrollTopRef,
    beginUserScroll,
    beginGesture,
    onKeyDown: onScrollKeyDown,
    onScroll: trackScroll,
  } = useScrollFollow(messagesContainerRef, isVisible, { blocked: blockBottomFollow });

  const projectRoots = useProjectRoots(projectPath);
  useEffect(preloadDiffRenderer, []);

  const registerMessageRef = useCallback((id: string, element: HTMLElement | null) => {
    if (element) messageRefs.current.set(id, element);
    else messageRefs.current.delete(id);
  }, []);

  const items = useChatRenderItems(sessionId, messages, assistantLabel, gate);
  const place = useCallback(() => {
    const container = messagesContainerRef.current;
    if (!container) return false;
    if (!restoreChatScroll(sessionId, container, messageRefs.current)) {
      followNow();
      return false;
    }
    keepAtBottomRef.current = false;
    lastScrollTopRef.current = container.scrollTop;
    return true;
  }, [sessionId, followNow, keepAtBottomRef, lastScrollTopRef]);
  const { shown, partial, belowHidden, mountAll } = useTranscriptWindow({
    items,
    savedKey: () => savedChatRow(sessionId),
    viewportRef: messagesContainerRef,
    contentRef,
    lastTop: lastScrollTopRef,
    place,
    showAll: activeCommentId !== null,
    isVisible,
  });
  belowHiddenRef.current = belowHidden;
  const trackMounted = useCallback(
    (container: HTMLElement) => {
      const moved = trackScroll(container);
      // The end of the mounted rows is not the end of the chat.
      if (belowHiddenRef.current) keepAtBottomRef.current = false;
      return moved;
    },
    [trackScroll, keepAtBottomRef]
  );
  const partialRef = useRef(partial);
  partialRef.current = partial;
  const highlightRevision = useMemo(() => [shown, streamingAssistant], [shown, streamingAssistant]);

  const loading = isLoadingOlderMessages || isLoadingInitialHistory;
  // Pages join the ends of the transcript, so both have to be mounted first.
  const olderRequest = hasOlderMessages && !partial ? onLoadOlderMessages : undefined;
  const newerRequest = useMemo(() => newer && !partial ? () => loadNewer(sessionId) : undefined, [newer, partial, loadNewer, sessionId]);

  const loadPage = useCallback(
    (move: Direction = "older", retry = false) => {
      const container = messagesContainerRef.current;
      if (!container || !isVisible || prependAnchorRef.current || loading || (replayError && !retry)) return;
      const load = move === "older" ? olderRequest : newerRequest;
      if (!load) return;

      const anchor = {
        messages,
        scrollHeight: historyHeight(container),
        scrollTop: container.scrollTop,
        row: visibleRow(container),
        direction: move,
      };
      restoring.current = false;
      prependAnchorRef.current = anchor;
      keepAtBottomRef.current = false;

      void load().then(
        (applied) => {
          if (prependAnchorRef.current !== anchor) return;
          if (!applied) { prependAnchorRef.current = null; return; }
          requestAnimationFrame(() => {
            if (prependAnchorRef.current === anchor && anchor.messages === latestMessagesRef.current)
              prependAnchorRef.current = null;
          });
        },
        () => { if (prependAnchorRef.current === anchor) prependAnchorRef.current = null; }
      );
    },
    [historyHeight, olderRequest, newerRequest, loading, replayError, isVisible, messages, keepAtBottomRef]
  );

  useLayoutEffect(() => {
    resetBottomFollow();
    prependAnchorRef.current = null;
    const container = messagesContainerRef.current;
    const anchors = messageRefs.current;
    restoring.current = !place();
    return () => {
      prependAnchorRef.current = null;
      if (!container) return;
      const following = keepAtBottomRef.current;
      // Without a keyed row the position is relative to rows not mounted yet.
      if (partialRef.current && !following && !visibleRow(container)?.key) return;
      saveChatScroll(sessionId, container, following, anchors);
    };
  }, [sessionId, resetBottomFollow, keepAtBottomRef, place]);

  useLayoutEffect(() => {
    const container = messagesContainerRef.current;
    if (!container) return;
    if (restoring.current && restoreChatScroll(sessionId, container, messageRefs.current)) {
      restoring.current = false;
      keepAtBottomRef.current = false;
      lastScrollTopRef.current = container.scrollTop;
      return;
    }

    const anchor = prependAnchorRef.current;
    if (anchor && anchor.messages !== messages) {
      if (isLoadingOlderMessages) {
        anchor.messages = messages;
        anchor.scrollHeight = historyHeight(container);
        anchor.scrollTop = container.scrollTop;
        return;
      }
      if (!restoreRow(container, anchor.row)) {
        const delta = anchor.direction === "older" ? historyHeight(container) - anchor.scrollHeight : 0;
        container.scrollTop = anchor.scrollTop + delta;
      }
      keepAtBottomRef.current = false;
      lastScrollTopRef.current = container.scrollTop;
      prependAnchorRef.current = null;
      return;
    }
    scheduleBottomFollow();
  }, [sessionId, historyHeight, keepAtBottomRef, isLoadingOlderMessages, isWaiting, messages, streamingAssistant, scheduleBottomFollow, lastScrollTopRef]);

  useEffect(() => {
    if (!isVisible) return;
    const content = contentRef.current;
    const container = messagesContainerRef.current;
    let disposed = false;
    const resized = () => {
      if (disposed) return;
      const anchor = prependAnchorRef.current;
      const box = messagesContainerRef.current;
      if (anchor && box && loadingOlderRef.current) {
        anchor.scrollHeight = historyHeight(box);
        anchor.scrollTop = box.scrollTop;
      }
      scheduleBottomFollow();
    };
    const observer = typeof ResizeObserver !== "undefined" && content ? new ResizeObserver(resized) : null;
    if (content) observer?.observe(content);
    if (container) observer?.observe(container);
    scheduleBottomFollow();
    return () => { disposed = true; observer?.disconnect(); };
  }, [historyHeight, sessionId, isVisible, scheduleBottomFollow]);

  useEffect(() => {
    const handleScrollToSpawn = (event: Event) => {
      const detail = (event as CustomEvent<{ sessionId?: string; spawnId?: string }>).detail;
      if (detail?.sessionId !== sessionId || !detail.spawnId) return;
      if (partialRef.current) mountAll();
      const target = messageRefs.current.get(detail.spawnId);
      if (!target) return;
      beginUserScroll();
      keepAtBottomRef.current = false;
      target.scrollIntoView({ behavior: "smooth", block: "center" });
    };
    window.addEventListener(LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT, handleScrollToSpawn);
    return () => { window.removeEventListener(LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT, handleScrollToSpawn); };
  }, [sessionId, beginUserScroll, keepAtBottomRef, mountAll]);

  const loadingStatus = isLoadingInitialHistory
    ? "Loading conversation history…"
    : isLoadingOlderMessages
      ? direction === "older" ? "Loading older messages…" : "Loading newer messages…"
      : null;

  return (
    <VtbEntityCopyProvider>
      <ConversationVtbEntityScopeProvider projectPath={projectPath}>
        <MarkdownProjectRootProvider projectPath={projectPath} projectRoots={projectRoots}>
          <div
            {...paneAttributes("chat-transcript", sessionId)}
            {...paneEntry}
            ref={messagesContainerRef}
            className="min-h-0 flex-1 overflow-y-auto p-4"
            data-testid="chat-messages-scroll"
            data-transcript-viewport
            {...{ [TRANSCRIPT_COMMENTS_ATTRIBUTE]: "" }}
            role="region"
            aria-label="Conversation transcript"
            data-transcript-cursor={cursor.state}
            data-owns-escape={cursor.state === "active" ? "" : undefined}
            onFocus={cursor.onFocus}
            onBlur={cursor.onBlur}
            onWheel={(e) => {
              if (e.deltaY > 0 && newer && nearBottom(e.currentTarget)) loadPage("newer");
              if (e.deltaY < 0) {
                beginUserScroll();
                if (e.currentTarget.scrollTop <= HISTORY_LOAD_THRESHOLD_PX) loadPage();
              }
            }}
            onTouchStart={beginGesture}
            onPointerDown={(e) => {
              cursor.onPointerDown();
              if (e.target === e.currentTarget) beginGesture();
            }}
            onKeyDown={(e) => {
              if (partial && (e.key === "Home" || (e.key === "a" && (e.metaKey || e.ctrlKey)))) mountAll();
              onScrollKeyDown(e.nativeEvent);
              cursor.onKeyDown(e);
            }}
            onMouseUp={trackSelection}
            onKeyUp={trackSelection}
            onScroll={(e) => {
              const container = e.currentTarget;
              if (hasInlineScrollFollow(container)) {
                keepAtBottomRef.current = false;
                lastScrollTopRef.current = container.scrollTop;
                return;
              }
              const previous = lastScrollTopRef.current;
              const { top, movedUp } = trackMounted(container);
              if (newer && previous !== null && top > previous && nearBottom(container)) loadPage("newer");
              if (top <= HISTORY_LOAD_THRESHOLD_PX && movedUp) loadPage();
              const anchor = prependAnchorRef.current;
              if (anchor && anchor.scrollTop !== container.scrollTop) {
                anchor.scrollHeight = historyHeight(container);
                anchor.scrollTop = container.scrollTop;
                anchor.row = visibleRow(container);
              }
            }}
          >
            <div ref={cursorOverlayRef} className="transcript-cursor" aria-hidden="true" data-testid="transcript-cursor">
              <span className="transcript-cursor-caret" />
            </div>
            <TranscriptCommentMarks viewportRef={messagesContainerRef} comments={textComments} activeId={activeCommentId} numbers={commentNumbers} revision={highlightRevision} onOpen={onOpenComment} />
            {isEmpty && !isActive && !loading && !replayError && !olderRequest && !newer && <ChatEmptyState notice={notice} />}
            {olderRequest && !replayError && (
              <button type="button" className="block mx-auto mb-2 min-h-6 text-secondary underline" disabled={loading} onClick={() => { loadPage(); }}>
                Load older messages
              </button>
            )}
            {loadingStatus && (
              <div ref={loadingStatusRef} className="pb-4 text-center text-secondary text-[var(--color-fg-mute)]" role="status">
                {loadingStatus}
              </div>
            )}
            <div ref={contentRef} className="chat-measure min-w-0 flex flex-col gap-4">
              {replayError && (
                <div className="text-center text-secondary text-[var(--color-warn)]" role="status">
                  <span>{replayError}</span>
                  <button
                    type="button"
                    className="block mx-auto mt-1 min-h-6 underline"
                    onClick={() => {
                      if (olderRequest || newerRequest) loadPage(direction, true);
                      else retryHistory(sessionId);
                    }}
                  >
                    Retry history
                  </button>
                </div>
              )}
              <TranscriptItems items={shown} sessionId={sessionId} messages={messages} assistantLabel={assistantLabel} isActive={isActive} turnLive={isWaiting || streamingAssistant !== null} streamingAssistant={streamingAssistant} registerRef={registerMessageRef} />
              {isWaiting && !awaitsAnswer(messages) && <ThinkingIndicator label={activityLabel ?? undefined} style={thinkingIndicatorStyle} />}
              {!isWaiting && compactionSummary && (
                <div className="flex justify-start" data-testid="chat-compaction-summary" role="status" aria-live="polite">
                  <span className="text-secondary text-[var(--color-fg-mute)]">
                    Conversation compacted{compactionSummary.trigger ? ` (${compactionSummary.trigger})` : ""}
                    {compactionSummary.preTokens !== null ? ` · ${compactionSummary.preTokens.toLocaleString()} tokens before compaction` : ""}
                  </span>
                </div>
              )}
              {footer}
            </div>
            {commentOverlays}
          </div>
          {newer && (
            <div className="flex flex-wrap items-center justify-center gap-x-4 py-1 text-secondary">
              <button type="button" className="min-h-6 underline" disabled={loading} onClick={() => { loadPage("newer", true); }}>
                Load newer messages
              </button>
              <button type="button" className="min-h-6 underline" onClick={() => {
                prependAnchorRef.current = null;
                resetBottomFollow();
                mountAll();
                jumpToLatest(sessionId);
                scheduleBottomFollow();
              }}>
                Jump to latest
              </button>
            </div>
          )}
        </MarkdownProjectRootProvider>
      </ConversationVtbEntityScopeProvider>
    </VtbEntityCopyProvider>
  );
}
