import { phaseOf } from "../../chat/sessionPhase";
import { useRef, type ReactNode, type RefObject } from "react";
import type { ChatMessage, ChatSession } from "../../stores/chatStore";
import {
  TRANSCRIPT_COMMENTS_ATTRIBUTE,
  type PendingTextComment,
} from "./assistantTextComments";
import { isAreaKey } from "./chatAreas";
import { ChatTranscript } from "./ChatMessages";
import { ConversationVtbEntityScopeProvider } from "../shared/vtbEntityScope";
import { useMainChatCommentsOn } from "./mainChatComments";
import { TranscriptCommentMarks } from "./TranscriptCommentMarks";
import {
  useTranscriptComments,
  type AddTranscriptComment,
} from "./useTranscriptComments";
import "./transcriptCursor.css";

export function DiscussionTranscript({
  discussionId,
  viewportRef,
  session,
  messages,
  earlier,
  comments,
  activeCommentId,
  commentNumbers,
  onOpenComment,
  onExit,
  onBelow,
  onAddComment,
  onSendToMain,
}: {
  discussionId: string;
  viewportRef: RefObject<HTMLDivElement | null>;
  session: ChatSession | undefined;
  messages: readonly ChatMessage[];
  earlier: ReactNode;
  comments: readonly PendingTextComment[];
  activeCommentId: string | null;
  commentNumbers: ReadonlyMap<string, number>;
  onOpenComment: (id: string) => void;
  /** Esc: back to the composer. */
  onExit: () => void;
  /** ⌘⌥↓: down to the pending comments, else the composer. */
  onBelow: () => void;
  onAddComment: AddTranscriptComment;
  onSendToMain?: AddTranscriptComment | undefined;
}) {
  const contentRef = useRef<HTMLDivElement>(null);
  const overlayRef = useRef<HTMLDivElement>(null);

  const { cursor, trackSelection, overlays } = useTranscriptComments({
    viewportRef,
    contentRef,
    overlayRef,
    resetKey: session?.id ?? "",
    onExit,
    onAddComment,
    onSendToMain,
  });
  const main = useMainChatCommentsOn(discussionId);

  return (
    <div
      ref={viewportRef}
      className="selection-mini-messages"
      tabIndex={-1}
      role="region"
      aria-label="Discussion transcript"
      data-discussion-transcript={discussionId}
      data-focus-halo="none"
      data-transcript-cursor={cursor.state}
      data-owns-escape={cursor.state === "active" ? "" : undefined}
      {...{ [TRANSCRIPT_COMMENTS_ATTRIBUTE]: "" }}
      onFocus={cursor.onFocus}
      onBlur={cursor.onBlur}
      onPointerDown={cursor.onPointerDown}
      onKeyDown={(event) => {
        if (
          event.target === event.currentTarget &&
          isAreaKey(event, "ArrowDown")
        ) {
          event.preventDefault();
          onBelow();
          return;
        }

        cursor.onKeyDown(event);
      }}
      onMouseUp={trackSelection}
      onKeyUp={trackSelection}
    >
      <div ref={overlayRef} className="transcript-cursor" aria-hidden="true">
        <span className="transcript-cursor-caret" />
      </div>

      <div ref={contentRef}>
        {earlier}
        {session && (
          <ConversationVtbEntityScopeProvider projectPath={session.projectPath}>
            <ChatTranscript
              sessionId={session.id}
              messages={messages}
              assistantLabel="Assistant"
              isActive={!!phaseOf(session).backend}
              streamingAssistant={session.streamingAssistant ?? null}
            />
          </ConversationVtbEntityScopeProvider>
        )}
      </div>

      {overlays}
      <TranscriptCommentMarks
        viewportRef={viewportRef}
        comments={comments}
        activeId={activeCommentId}
        numbers={commentNumbers}
        revision={messages}
        onOpen={onOpenComment}
      />
      {main && (
        <TranscriptCommentMarks
          viewportRef={viewportRef}
          comments={main.comments}
          activeId={main.activeId}
          numbers={main.numbers}
          revision={messages}
          onOpen={main.open}
        />
      )}
    </div>
  );
}
