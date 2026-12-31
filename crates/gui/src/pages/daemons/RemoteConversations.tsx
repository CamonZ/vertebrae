import { useMemo, useState } from "react";
import type { RemoteConversation } from "../../bindings";
import { replayLinesToChatMessages } from "../../chat/replay";
import { harnessDisplayName } from "../../components/ChatWindow/chatHelpers";
import { chatMessagesToThread } from "../../components/ChatWindow/chatMessagesToThread";
import { EmptyState } from "../../components/molecules/EmptyState";
import { EventLog, Thread } from "../../components/thread";
import type { ChatMessage } from "../../stores/chatStore";
import { formatAgo } from "../../utils/formatRelative";

function messagesOf(chat: RemoteConversation): ChatMessage[] {
  switch (chat.transcript.kind) {
    case "harness_events":
      return replayLinesToChatMessages(chat.transcript.value, {
        id: chat.id,
        createdAt: chat.created_at,
        providerResumeId: chat.provider_resume_id,
      });
    case "chat_messages":
      return chat.transcript.value as unknown as ChatMessage[];
    case "unavailable":
      return [];
  }
}

/**
 * The transcript, read-only. It is drawn without a chat session or a project
 * root, so nothing in it resolves against this computer's chats or files.
 */
function Transcript({ chat }: { chat: RemoteConversation }) {
  const messages = useMemo(() => messagesOf(chat), [chat]);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());

  if (chat.transcript.kind === "unavailable") {
    return <p className="task-work-meta">Its location could not read this transcript.</p>;
  }
  if (messages.length === 0) return <p className="task-work-meta">No messages yet.</p>;

  const thread = chatMessagesToThread(messages, {
    assistantLabel: harnessDisplayName(chat.harness),
    expanded,
    onToggleTool: (toolId) => {
      setExpanded((previous) => {
        const next = new Set(previous);
        if (!next.delete(toolId)) next.add(toolId);
        return next;
      });
    },
  });
  return (
    <>
      {chat.truncated && <p className="task-work-meta">Earlier messages are not shown.</p>}
      <EventLog mode="bare">
        <Thread thread={thread} depth={0} mode="bare" reveal="shallow" showHead={false} interactive />
      </EventLog>
    </>
  );
}

function Conversation({ chat, startsOpen }: { chat: RemoteConversation; startsOpen: boolean }) {
  const [isOpen, setIsOpen] = useState(startsOpen);
  return (
    <details
      className="task-work-chat"
      open={isOpen}
      onToggle={(event) => { if (event.target === event.currentTarget) setIsOpen(event.currentTarget.open); }}
    >
      <summary>
        <span className="task-work-chat-title">{chat.title?.trim() || chat.label}</span>
        <span className="task-work-meta">
          {harnessDisplayName(chat.harness)} · updated {formatAgo(chat.updated_at)}
        </span>
      </summary>
      {isOpen && <div className="task-work-transcript"><Transcript chat={chat} /></div>}
    </details>
  );
}

/** A task's saved conversations at its location, the newest one open. */
export function RemoteConversations({ chats }: { chats: readonly RemoteConversation[] }) {
  if (chats.length === 0) {
    return (
      <EmptyState title="No conversations" description="This location has no saved conversations about the task." />
    );
  }
  return (
    <section aria-label="Conversations" className="task-work-section">
      {chats.map((chat, index) => <Conversation key={chat.id} chat={chat} startsOpen={index === 0} />)}
    </section>
  );
}
