import { parseSessionLogs, type ConversationEvent } from "../types/conversation";
import { sanitizeSessionMessages } from "./chatMessagePolicy";
import { backgroundOutcomeMessages, EMPTY_BACKGROUND_WORK, foldBackgroundEvent } from "./backgroundWork";
import type { ChatMessage, ChatSession } from "./chatSession";
export type ReplayContext = Pick<ChatSession, "id" | "createdAt" | "providerResumeId" | "steeringTurnIds">;

function conversationEventToChatMessage(event: ConversationEvent): ChatMessage | null {
  if (event.kind === "gate_evaluation") return event;
  if (event.kind === "user_message")
    return {
      kind: "user",
      text: event.text,
      timestamp: event.timestamp,
      ...(event.inputId ? { inputId: event.inputId } : {}),
      ...(event.turnId ? { turnId: event.turnId } : {}),
    };
  return assistantOrTool(event);
}
function assistantOrTool(event: ConversationEvent): ChatMessage | null {
  if (event.kind === "assistant_message")
    return {
      kind: "assistant",
      text: event.text,
      timestamp: event.timestamp,
      ...(event.itemId ? { itemId: event.itemId } : {}),
      ...(event.turnId ? { turnId: event.turnId } : {}),
      ...(event.lifecycle ? { lifecycle: event.lifecycle, isPartial: event.lifecycle === "streaming" } : {}),
      ...(event.parentToolUseId ? { parentToolUseId: event.parentToolUseId } : {}),
    };
  if (event.kind === "tool_call")
    return {
      kind: "tool_call",
      toolName: event.toolName,
      toolId: event.toolId,
      input: JSON.stringify(event.input),
      timestamp: event.timestamp,
      ...(event.parentToolUseId ? { parentToolUseId: event.parentToolUseId } : {}),
    };
  return resultOrStatus(event);
}
function resultOrStatus(event: ConversationEvent): ChatMessage | null {
  if (event.kind === "tool_result")
    return {
      kind: "tool_result",
      toolId: event.toolUseId,
      result: event.result,
      isError: event.isError,
      timestamp: event.timestamp,
      ...(event.parentToolUseId ? { parentToolUseId: event.parentToolUseId } : {}),
    };
  if (event.kind === "file_edit") return event;
  return statusMessage(event);
}
function statusMessage(event: ConversationEvent): ChatMessage | null {
  if (event.kind === "session_start")
    return { kind: event.kind, model: event.model, timestamp: event.timestamp };
  if (event.kind === "session_end" || event.kind === "task_notification") return event;
  if (event.kind === "thinking")
    return event.text.startsWith("[error]")
      ? { kind: "error", message: event.text.replace(/^\[error\]\s*/, ""), timestamp: event.timestamp }
      : null;
  return null;
}

/**
 * Project accumulated replay lines into chat messages.
 *
 * Log IDs are derived from each line's own harness event ID (not list
 * position) so prepending an older page never shifts the identity of
 * already-projected lines. Re-projecting the full accumulated line list is
 * intentional: `parseSessionLogs` is stateful across lines (delta merging,
 * tool-pair and file-edit pairing), so a page boundary is not a projection
 * boundary.
 */
export function replayLinesToChatMessages(lines: string[], session: ReplayContext): ChatMessage[] {
  const logs = lines.map((content) => {
    return {
      id: `local-replay-${session.id}-${replayEventId(content) ?? contentDigest(content)}`,
      step_execution_id: session.id,
      content,
      format: "harness",
      created_at: session.createdAt ?? "",
    };
  });

  let background = EMPTY_BACKGROUND_WORK;
  const messages: ChatMessage[] = [];

  for (const event of parseSessionLogs(logs)) {
    if (event.kind === "background_work" || event.kind === "background_roster") {
      // Replayed work is history, so it is never shown as running now.
      const result = foldBackgroundEvent(background, event, { live: false });

      background = result.state;
      messages.push(...backgroundOutcomeMessages(result.transitions));
      continue;
    }

    const message = conversationEventToChatMessage(event);
    if (!message) continue;
    const localTurnId =
      message.kind === "user" && message.inputId ? session.steeringTurnIds?.[message.inputId] : undefined;
    messages.push(message.kind === "user" && localTurnId ? { ...message, turnId: localTurnId } : message);
  }

  return sanitizeSessionMessages(messages, session.providerResumeId);
}

/** Deterministic content digest for lines without a harness event ID. */
function contentDigest(content: string): string {
  let hash = 0;

  for (let index = 0; index < content.length; index += 1) {
    hash = (Math.imul(31, hash) + content.charCodeAt(index)) | 0;
  }

  return (hash >>> 0).toString(36);
}
export function replayEventId(line: string | undefined): string | undefined {
  if (!line) return undefined;
  try {
    const row: unknown = JSON.parse(line);
    if (row && typeof row === "object" && "event_id" in row && typeof row.event_id === "string")
      return row.event_id;
  } catch {
    return undefined;
  }
}
