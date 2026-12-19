import type { LocalChatAnnotation } from "../bindings";
import { useChatStore, type ChatSession } from "../stores/chatStore";

/** The latest Vertebrae annotation of `kind` for one tool call, if any. */
export function useToolAnnotation(
  sessionId: string | null | undefined,
  toolId: string | null | undefined,
  kind: string
): LocalChatAnnotation | null {
  return useChatStore((state) => {
    if (!sessionId || !toolId) return null;
    const sessions: Partial<Record<string, ChatSession>> = state.sessions;
    return sessions[sessionId]?.toolAnnotations?.[toolId]?.[kind] ?? null;
  });
}
