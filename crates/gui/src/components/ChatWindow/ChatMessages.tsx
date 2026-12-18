import { usePreferencesStore } from "../../stores/preferencesStore";
import { withFileReferenceReplyIds } from "../../utils/fileReferenceReplyIds";
import { LiveAssistantText } from "./LiveAssistantText";
import { liveAssistantKey } from "../../chat/liveAssistantMessages";
import { ChatSessionContext } from "../thread/toolChange/ChatSessionContext";
import { TurnLiveContext } from "../thread/toolActivity/TurnLiveContext";
import { preloadDiffRenderer } from "../thread/toolChange/useWorktreeDelta";
import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { commands, type LocalChatGateBinding } from "../../bindings";
import type {
  ChatCompactionSummary,
  ChatMessage,
  StreamingAssistantMessage,
} from "../../stores/chatStore";
import { EventLog, Thread } from "../thread";
import type { ThreadModel } from "../thread";
import { chatMessagesToThread } from "./chatMessagesToThread";
import { PermissionRequestTurn } from "./PermissionRequestTurn";
import { UserQuestionTurn } from "./UserQuestionTurn";
import { useChatStore } from "../../stores/chatStore";
import { ThinkingIndicator } from "./ThinkingIndicator";
import { VtbEntityCopyProvider } from "../shared/VtbEntityLink";
import { ConversationVtbEntityScopeProvider } from "../shared/vtbEntityScope";
import { MarkdownProjectRootProvider } from "../shared/MarkdownContent";
import {
  CHAT_HELP_SHORTCUT,
  presentChatShortcut,
  type ChatShortcutDefinition,
} from "./chatShortcuts";
import {
  TRANSCRIPT_COMMENTS_ATTRIBUTE,
  type PendingTextComment,
  type TextSelectionAnchor,
} from "./assistantTextComments";
import { TranscriptCommentMarks } from "./TranscriptCommentMarks";
import { useScrollFollow } from "./useScrollFollow";
import { restoreChatScroll, saveChatScroll } from "../../stores/uiSelectors";
import { hasInlineScrollFollow } from "./useInlineScrollFollow";
import { useTranscriptComments } from "./useTranscriptComments";
import {
  focusBelowTranscript,
  focusPaneComposer,
  isAreaKey,
} from "./chatAreas";
import "./chatComments.css";
import "./transcriptCursor.css";

const LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT = "local-chat-scroll-to-spawn";
const HISTORY_LOAD_THRESHOLD_PX = 240;
const NO_TEXT_COMMENTS: readonly PendingTextComment[] = [];
const NO_COMMENT_NUMBERS: ReadonlyMap<string, number> = new Map();

interface ChatEmptyStateProps {
  notice?: ReactNode;
  chatHelpShortcut?: ChatShortcutDefinition | null;
}

export function ChatEmptyState({
  notice,
  chatHelpShortcut = CHAT_HELP_SHORTCUT,
}: ChatEmptyStateProps) {
  const shortcut = presentChatShortcut(chatHelpShortcut);

  return (
    <div
      className="flex h-full flex-col items-center justify-center text-center"
      data-testid="chat-empty-state"
    >
      <div
        className="mb-4 flex h-12 w-12 items-center justify-center rounded-full bg-[var(--color-fg)]/8"
        data-chat-icon-tone="grayscale"
        data-testid="chat-empty-state-icon"
      >
        <svg
          className="h-6 w-6 text-[var(--color-fg-mute)]"
          fill="none"
          stroke="currentColor"
          viewBox="0 0 24 24"
          aria-hidden="true"
        >
          <path
            strokeLinecap="round"
            strokeLinejoin="round"
            strokeWidth={1.5}
            d="M8 12h.01M12 12h.01M16 12h.01M21 12c0 4.418-4.03 8-9 8a9.863 9.863 0 01-4.255-.949L3 20l1.395-3.72C3.512 15.042 3 13.574 3 12c0-4.418 3.582-8 9-8s9 3.582 9 8z"
          />
        </svg>
      </div>
      {notice ?? (
        <>
          <p className="text-content text-[var(--color-fg-soft)]">
            Create, edit, and delete tasks, steps, and workflows
          </p>
          <p className="mt-1 text-secondary text-[var(--color-fg-mute)]">
            Or run a task through a workflow
          </p>
          {shortcut ? (
            <p
              className="mt-3 text-secondary text-[var(--color-fg-mute)]"
              data-testid="chat-help-shortcut-hint"
              aria-label={`Press ${shortcut.ariaLabel} to show keyboard shortcuts`}
            >
              Press{" "}
              {shortcut.keys.map((key) => (
                <kbd key={key}>{key}</kbd>
              ))}{" "}
              for chat help
            </p>
          ) : (
            <p
              className="mt-3 text-secondary text-[var(--color-fg-mute)]"
              data-testid="chat-help-shortcut-fallback"
            >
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
  | {
      kind: "permission";
      key: string;
      message: Extract<ChatMessage, { kind: "permission_request" }>;
    }
  | {
      kind: "user_question";
      key: string;
      message: Extract<ChatMessage, { kind: "user_question" }>;
    };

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

    const thread = chatMessagesToThread(segment, {
      assistantLabel,
      gate: gate ?? null,
      expanded: expandedToolIds,
      onToggleTool,
    });

    const liveSlots = new Map<
      string,
      Extract<ChatMessage, { kind: "assistant" }>[]
    >();

    for (const message of segment) {
      if (
        message.kind !== "assistant" ||
        !message.itemId ||
        message.parentToolUseId ||
        (message.lifecycle ??
          (message.isPartial ? "streaming" : "completed")) !== "streaming"
      )
        continue;

      const slots = liveSlots.get(message.itemId) ?? [];
      slots.push(message);
      liveSlots.set(message.itemId, slots);
    }

    for (const turn of thread.turns)
      for (const row of turn.messages) {
        if (
          row.type !== "agent" ||
          !row.itemId ||
          (row.lifecycle ?? (row.streaming ? "streaming" : "completed")) !==
            "streaming"
        )
          continue;

        const slot = liveSlots.get(row.itemId)?.shift();
        if (slot)
          row.prose = (
            <LiveAssistantText
              sessionId={sessionId}
              liveKey={liveAssistantKey(slot)}
              fallback={slot.text}
            />
          );
      }

    items.push({
      kind: "thread",
      key: `thread-${segmentSeq++}`,
      thread,
    });

    segment = [];
  };

  withFileReferenceReplyIds(messages).forEach((message, index) => {
    if (message.kind === "permission_request") {
      flushSegment();
      items.push({
        kind: "permission",
        key: message.requestId ?? `permission-${index}`,
        message,
      });
      return;
    }
    if (message.kind === "user_question") {
      flushSegment();
      items.push({
        kind: "user_question",
        key: message.requestId,
        message,
      });
      return;
    }

    segment.push(message);
  });

  flushSegment();
  return items;
}

interface HistoricalChatItemsProps {
  items: readonly ChatRenderItem[];
  sessionId: string;
  isActive: boolean;
  registerRef?: (id: string, element: HTMLElement | null) => void;
  resolveUserQuestion: (sessionId: string, requestId: string) => void;
  markUserQuestionUnavailable: (sessionId: string, requestId: string) => void;
}

const HistoricalChatItems = memo(function HistoricalChatItems({
  items,
  sessionId,
  isActive,
  registerRef,
  resolveUserQuestion,
  markUserQuestionUnavailable,
}: HistoricalChatItemsProps) {
  return items.map((item) =>
    item.kind === "thread" ? (
      <ChatSessionContext.Provider key={item.key} value={sessionId}>
        <EventLog mode="bare">
          <Thread
            thread={item.thread}
            depth={0}
            mode="bare"
            reveal="shallow"
            showHead={false}
            interactive
            registerRef={registerRef}
          />
        </EventLog>
      </ChatSessionContext.Provider>
    ) : item.kind === "permission" ? (
      <PermissionRequestTurn
        key={item.key}
        message={item.message}
        onSettled={(requestId, status) =>
          useChatStore
            .getState()
            .setPermissionRequestStatus(sessionId, requestId, status)
        }
      />
    ) : (
      <UserQuestionTurn
        key={item.key}
        message={item.message}
        sessionAvailable={isActive}
        onResolved={(requestId) => resolveUserQuestion(sessionId, requestId)}
        onUnavailable={(requestId) =>
          markUserQuestionUnavailable(sessionId, requestId)
        }
      />
    )
  );
});

/**
 * A session's transcript rows: settled history, live assistant text and the
 * streaming tail. Shared by the chat panel and inline selection discussions.
 */
export function ChatTranscript({
  sessionId,
  messages,
  assistantLabel,
  gate,
  isActive,
  turnLive = true,
  streamingAssistant,
  registerRef,
}: {
  sessionId: string;
  messages: readonly ChatMessage[];
  assistantLabel: string;
  gate?: LocalChatGateBinding | null;
  isActive: boolean;
  /** False once the turn has ended; stale pending tool calls stop reading as in flight. */
  turnLive?: boolean;
  streamingAssistant: StreamingAssistantMessage | null;
  registerRef?: (id: string, element: HTMLElement | null) => void;
}) {
  const resolveUserQuestion = useChatStore(
    (state) => state.resolveUserQuestion
  );
  const markUserQuestionUnavailable = useChatStore(
    (state) => state.markUserQuestionUnavailable
  );
  // This state lives above individual rows so future virtualization can
  // unmount/remount them without discarding the user's expansion choices.
  const [expandedToolIds, setExpandedToolIds] = useState<ReadonlySet<string>>(
    () => new Set()
  );
  const toggleTool = useCallback((toolId: string) => {
    setExpandedToolIds((current) => {
      const next = new Set(current);
      if (next.has(toolId)) next.delete(toolId);
      else next.add(toolId);
      return next;
    });
  }, []);
  const renderItems = useMemo(
    () =>
      buildChatRenderItems(
        sessionId,
        messages,
        assistantLabel,
        gate,
        expandedToolIds,
        toggleTool
      ),
    [sessionId, assistantLabel, gate, expandedToolIds, messages, toggleTool]
  );
  const streamingTail = useMemo(() => {
    if (!streamingAssistant) return null;
    const last = messages[messages.length - 1];
    if (
      last?.kind === "assistant" &&
      last.isPartial &&
      !last.parentToolUseId &&
      last.text === streamingAssistant.text
    ) {
      return null;
    }
    return chatMessagesToThread(
      [
        {
          kind: "assistant" as const,
          text: streamingAssistant.text,
          timestamp: streamingAssistant.timestamp,
          isPartial: true,
          lifecycle: "streaming",
          ...(streamingAssistant.itemId
            ? { itemId: streamingAssistant.itemId }
            : {}),
        },
      ],
      { assistantLabel }
    );
  }, [assistantLabel, messages, streamingAssistant]);

  return (
    <TurnLiveContext.Provider value={turnLive}>
      <HistoricalChatItems
        items={renderItems}
        sessionId={sessionId}
        isActive={isActive}
        registerRef={registerRef}
        resolveUserQuestion={resolveUserQuestion}
        markUserQuestionUnavailable={markUserQuestionUnavailable}
      />
      {streamingTail && (
        <div data-testid="chat-streaming-tail">
          <ChatSessionContext.Provider value={sessionId}>
            <EventLog mode="bare">
              <Thread
                thread={streamingTail}
                depth={0}
                mode="bare"
                reveal="shallow"
                showHead={false}
                interactive
              />
            </EventLog>
          </ChatSessionContext.Provider>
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
  isLoadingOlderMessages?: boolean;
  replayError?: string | null;
  onLoadOlderMessages?: () => Promise<boolean>;
  onAddComment?: (anchor: TextSelectionAnchor, body: string) => void;
  /** Pending text comments, highlighted in the transcript. */
  textComments?: readonly PendingTextComment[];
  /** The comment whose composer chip is hovered or pinned. */
  activeCommentId?: string | null;
  /** Each pending comment's number, as on its composer chip. */
  commentNumbers?: ReadonlyMap<string, number>;
  /** Open a text comment's details from its transcript highlight. */
  onOpenComment?: (id: string) => void;
  /** Rendered inline after the last message, such as gate steering. */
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
  const retryHistory = useChatStore(
    (state) => state.refreshProviderThreadSession
  );
  const thinkingIndicatorStyle = usePreferencesStore(
    (state) => state.thinkingIndicatorStyle
  );
  const messagesContainerRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const cursorOverlayRef = useRef<HTMLDivElement>(null);
  const {
    cursor,
    trackSelection,
    overlays: commentOverlays,
  } = useTranscriptComments({
    viewportRef: messagesContainerRef,
    contentRef,
    overlayRef: cursorOverlayRef,
    resetKey: sessionId,
    // A disabled composer cannot take focus; then just leave the transcript.
    onExit: () => {
      const transcript = messagesContainerRef.current;
      if (!focusPaneComposer(transcript)) transcript?.blur();
    },
    onAddComment,
  });

  const loadingOlderRef = useRef(isLoadingOlderMessages);
  loadingOlderRef.current = isLoadingOlderMessages;

  const latestMessagesRef = useRef(messages);
  latestMessagesRef.current = messages;
  const prependAnchorRef = useRef<{
    messages: readonly ChatMessage[];
    scrollHeight: number;
    scrollTop: number;
  } | null>(null);
  const messageRefs = useRef(new Map<string, HTMLElement>());
  const blockBottomFollow = useCallback(
    (viewport: HTMLElement) =>
      activeCommentId !== null ||
      !!prependAnchorRef.current ||
      hasInlineScrollFollow(viewport),
    [activeCommentId]
  );
  const {
    schedule: scheduleBottomFollow,
    reset: resetBottomFollow,
    following: keepAtBottomRef,
    lastTop: lastScrollTopRef,
    beginUserScroll,
    beginGesture,
    onKeyDown: onScrollKeyDown,
    onScroll: trackScroll,
  } = useScrollFollow(messagesContainerRef, isVisible, {
    blocked: blockBottomFollow,
  });
  const [projectRoots, setProjectRoots] = useState<readonly string[]>(
    projectPath ? [projectPath] : []
  );
  const highlightRevision = useMemo(
    () => [messages, streamingAssistant],
    [messages, streamingAssistant]
  );
  // Tool calls with file changes render as diffs; warm Pierre ahead of them.
  useEffect(preloadDiffRenderer, []);
  const registerMessageRef = useCallback(
    (id: string, element: HTMLElement | null) => {
      if (element) {
        messageRefs.current.set(id, element);
      } else {
        messageRefs.current.delete(id);
      }
    },
    []
  );
  const handleLoadOlderMessages = useCallback(
    (retry = false) => {
      const container = messagesContainerRef.current;
      if (
        !container ||
        !onLoadOlderMessages ||
        !hasOlderMessages ||
        isLoadingOlderMessages ||
        isLoadingInitialHistory ||
        (replayError && !retry) ||
        prependAnchorRef.current ||
        !isVisible
      ) {
        return;
      }
      const anchor = {
        messages,
        scrollHeight: container.scrollHeight,
        scrollTop: container.scrollTop,
      };
      prependAnchorRef.current = anchor;
      keepAtBottomRef.current = false;

      void onLoadOlderMessages().then(
        (applied) => {
          if (prependAnchorRef.current !== anchor) return;

          if (!applied) {
            prependAnchorRef.current = null;
            return;
          }

          requestAnimationFrame(() => {
            if (prependAnchorRef.current !== anchor) return;

            if (anchor.messages === latestMessagesRef.current) {
              prependAnchorRef.current = null;
            }
          });
        },
        () => {
          if (prependAnchorRef.current === anchor)
            prependAnchorRef.current = null;
        }
      );
    },
    [
      hasOlderMessages,
      isLoadingOlderMessages,
      isLoadingInitialHistory,
      replayError,
      isVisible,
      messages,
      onLoadOlderMessages,
      keepAtBottomRef,
    ]
  );

  useEffect(() => {
    let cancelled = false;
    setProjectRoots(projectPath ? [projectPath] : []);
    if (!projectPath) return () => undefined;

    void commands
      .getLocalFileRoots(projectPath)
      .then((result) => {
        if (!cancelled && result.status === "ok") {
          setProjectRoots(result.data);
        }
      })
      .catch((error) => {
        if (!cancelled) {
          console.warn("Could not resolve local chat worktree roots:", error);
        }
      });

    return () => {
      cancelled = true;
    };
  }, [projectPath]);

  useLayoutEffect(() => {
    resetBottomFollow();
    prependAnchorRef.current = null;
    // A chat returning to view (tab switch) resumes where it was read; the
    // live tail keeps following.
    const container = messagesContainerRef.current;
    // One Map for the component's life, filled by the row ref callbacks.
    const anchors = messageRefs.current;
    if (container && restoreChatScroll(sessionId, container, anchors)) {
      keepAtBottomRef.current = false;
      lastScrollTopRef.current = container.scrollTop;
    }

    return () => {
      prependAnchorRef.current = null;
      if (container) {
        saveChatScroll(sessionId, container, keepAtBottomRef.current, anchors);
      }
    };
  }, [sessionId, resetBottomFollow, keepAtBottomRef, lastScrollTopRef]);

  // Keep streaming updates inside this scroll container. Calling
  // scrollIntoView on every delta also scrolls ancestor containers and queues
  // a smooth animation for every line, which makes the entire chat panel jump
  // upward while the provider is responding.
  useLayoutEffect(() => {
    const container = messagesContainerRef.current;
    if (!container) return;
    const anchor = prependAnchorRef.current;
    if (anchor && anchor.messages !== messages) {
      if (isLoadingOlderMessages) {
        // Live messages may arrive while the page request is in flight. Move
        // the baseline forward without consuming the prepend anchor so only
        // the eventual height inserted above the viewport is compensated.
        anchor.messages = messages;
        anchor.scrollHeight = container.scrollHeight;
        anchor.scrollTop = container.scrollTop;
        return;
      }
      container.scrollTop =
        anchor.scrollTop + (container.scrollHeight - anchor.scrollHeight);
      lastScrollTopRef.current = container.scrollTop;
      prependAnchorRef.current = null;
      return;
    }
    scheduleBottomFollow();
  }, [
    isLoadingOlderMessages,
    isWaiting,
    messages,
    streamingAssistant,
    scheduleBottomFollow,
    lastScrollTopRef,
  ]);

  // Live text subscribers and lazy diffs can resize without rebuilding history.
  useEffect(() => {
    if (!isVisible) return;

    const content = contentRef.current;
    const container = messagesContainerRef.current;
    let disposed = false;

    const resized = () => {
      if (disposed) return;

      const anchor = prependAnchorRef.current;
      const container = messagesContainerRef.current;

      if (anchor && container && loadingOlderRef.current) {
        anchor.scrollHeight = container.scrollHeight;
        anchor.scrollTop = container.scrollTop;
      }

      scheduleBottomFollow();
    };

    const observer =
      typeof ResizeObserver !== "undefined" && content
        ? new ResizeObserver(resized)
        : null;

    if (content) observer?.observe(content);
    if (container) observer?.observe(container);

    scheduleBottomFollow();

    return () => {
      disposed = true;

      observer?.disconnect();
    };
  }, [sessionId, isVisible, scheduleBottomFollow]);

  useEffect(() => {
    const handleScrollToSpawn = (event: Event) => {
      const detail = (
        event as CustomEvent<{
          sessionId?: string;
          spawnId?: string;
        }>
      ).detail;
      if (detail?.sessionId !== sessionId || !detail.spawnId) return;

      const target = messageRefs.current.get(detail.spawnId);
      if (!target) return;

      beginUserScroll();
      keepAtBottomRef.current = false;

      target.scrollIntoView({ behavior: "smooth", block: "center" });
    };
    window.addEventListener(
      LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT,
      handleScrollToSpawn
    );
    return () =>
      window.removeEventListener(
        LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT,
        handleScrollToSpawn
      );
  }, [sessionId, beginUserScroll, keepAtBottomRef]);

  return (
    <VtbEntityCopyProvider>
      <ConversationVtbEntityScopeProvider projectPath={projectPath}>
        <MarkdownProjectRootProvider
          projectPath={projectPath}
          projectRoots={projectRoots}
        >
        <div
          ref={messagesContainerRef}
          className="min-h-0 flex-1 overflow-y-auto p-4"
          data-testid="chat-messages-scroll"
          data-transcript-viewport
          {...{ [TRANSCRIPT_COMMENTS_ATTRIBUTE]: "" }}
          tabIndex={-1}
          role="region"
          aria-label="Conversation transcript"
          // The caret is the focus indicator.
          data-focus-halo="none"
          data-transcript-cursor={cursor.state}
          // Esc clears the selection or returns to the composer, not the panel.
          data-owns-escape={cursor.state === "active" ? "" : undefined}
          onFocus={cursor.onFocus}
          onBlur={cursor.onBlur}
          onWheel={(event) => {
            if (event.deltaY < 0) {
              beginUserScroll();
              if (event.currentTarget.scrollTop <= HISTORY_LOAD_THRESHOLD_PX)
                handleLoadOlderMessages();
            }
          }}
          onTouchStart={beginGesture}
          onPointerDown={(event) => {
            cursor.onPointerDown();
            // Scrollbar drags target the scroller; clicks in messages do not.
            if (event.target === event.currentTarget) beginGesture();
          }}
          onKeyDown={(event) => {
            if (
              event.target === event.currentTarget &&
              isAreaKey(event, "ArrowDown")
            ) {
              // ⌘⌥↓: down to the pending comments, else the composer.
              if (focusBelowTranscript(event.currentTarget))
                event.preventDefault();
              return;
            }
            onScrollKeyDown(event.nativeEvent);
            cursor.onKeyDown(event);
          }}
          onMouseUp={trackSelection}
          onKeyUp={trackSelection}
          onScroll={(event) => {
            const container = event.currentTarget;
            if (hasInlineScrollFollow(container)) {
              // An inline turn owns this viewport while it streams. Its scroll
              // writes must not load main-chat history or trigger an end jump.
              keepAtBottomRef.current = false;
              lastScrollTopRef.current = container.scrollTop;
              return;
            }
            const { top, movedUp } = trackScroll(container);
            if (top <= HISTORY_LOAD_THRESHOLD_PX && movedUp)
              handleLoadOlderMessages();

            const anchor = prependAnchorRef.current;
            if (anchor) {
              anchor.scrollHeight = container.scrollHeight;
              anchor.scrollTop = container.scrollTop;
            }
          }}
        >
          <div
            ref={cursorOverlayRef}
            className="transcript-cursor"
            aria-hidden="true"
            data-testid="transcript-cursor"
          >
            <span className="transcript-cursor-caret" />
          </div>
          <TranscriptCommentMarks
            viewportRef={messagesContainerRef}
            comments={textComments}
            activeId={activeCommentId}
            numbers={commentNumbers}
            revision={highlightRevision}
            onOpen={onOpenComment}
          />
          {isEmpty && !isActive && !isLoadingInitialHistory && (
            <ChatEmptyState notice={notice} />
          )}
          {/* One turn rhythm: 16px between items, matching the bare event log. */}
          <div
            ref={contentRef}
            className="chat-measure min-w-0 flex flex-col gap-4"
          >
            {isLoadingInitialHistory && (
              <div
                className="text-center text-secondary text-[var(--color-fg-mute)]"
                role="status"
              >
                Loading conversation history…
              </div>
            )}
            {isLoadingOlderMessages && (
              <div
                className="text-center text-secondary text-[var(--color-fg-mute)]"
                role="status"
              >
                Loading older messages…
              </div>
            )}
            {replayError && (
              <div
                className="text-center text-secondary text-[var(--color-warn)]"
                role="status"
              >
                {replayError}
                <button
                  type="button"
                  onClick={() => {
                    if (hasOlderMessages && onLoadOlderMessages)
                      handleLoadOlderMessages(true);
                    else retryHistory(sessionId);
                  }}
                >
                  Retry history
                </button>
              </div>
            )}
            <ChatTranscript
              sessionId={sessionId}
              messages={messages}
              assistantLabel={assistantLabel}
              gate={gate}
              isActive={isActive}
              turnLive={isWaiting || streamingAssistant !== null}
              streamingAssistant={streamingAssistant}
              registerRef={registerMessageRef}
            />
            {isWaiting && (
              <ThinkingIndicator
                label={activityLabel ?? undefined}
                style={thinkingIndicatorStyle}
              />
            )}
            {!isWaiting && compactionSummary && (
              <div
                className="flex justify-start"
                data-testid="chat-compaction-summary"
                role="status"
                aria-live="polite"
              >
                <span className="text-secondary text-[var(--color-fg-mute)]">
                  Conversation compacted
                  {compactionSummary.trigger
                    ? ` (${compactionSummary.trigger})`
                    : ""}
                  {compactionSummary.preTokens !== null
                    ? ` · ${compactionSummary.preTokens.toLocaleString()} tokens before compaction`
                    : ""}
                </span>
              </div>
            )}
            {footer}
          </div>
          {commentOverlays}
        </div>
        </MarkdownProjectRootProvider>
      </ConversationVtbEntityScopeProvider>
    </VtbEntityCopyProvider>
  );
}
