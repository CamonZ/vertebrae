export type ConversationScope = "project" | "all";

export const CONVERSATION_SCOPE_KEY = "vertebrae.conversationScope";

export const ALL_PROJECTS_LABEL = "All projects";

export function parseConversationScope(raw: string | null): ConversationScope {
  return raw === "all" ? "all" : "project";
}

export function loadConversationScope(): ConversationScope {
  try {
    return parseConversationScope(localStorage.getItem(CONVERSATION_SCOPE_KEY));
  } catch {
    return "project";
  }
}

export function saveConversationScope(scope: ConversationScope) {
  try {
    localStorage.setItem(CONVERSATION_SCOPE_KEY, scope);
  } catch (error) {
    console.warn("[conversation_scope] could not save the scope", error);
  }
}
