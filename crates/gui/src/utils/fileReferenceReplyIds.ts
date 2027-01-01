import type { ChatMessage } from "../stores/chatStore";

export function withFileReferenceReplyIds(messages: readonly ChatMessage[]): ChatMessage[] {
  const counts = new Map<string, number>();
  return messages.map((message) => {
    if (message.kind !== "assistant") return message;
    const identity = JSON.stringify([message.turnId ?? null, message.timestamp]);
    const ordinal = counts.get(identity) ?? 0;
    counts.set(identity, ordinal + 1);
    return message.referenceReplyId
      ? message
      : { ...message, referenceReplyId: message.itemId ?? `legacy:${identity}:${String(ordinal)}` };
  });
}
