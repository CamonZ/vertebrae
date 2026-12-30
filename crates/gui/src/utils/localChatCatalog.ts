import { isOpenLocalChatConversation } from "./localChatDiscussion";
import {
  compareLocalChatSessionRecency,
  hasLocalChatUserMessage,
  isDisposableClosedLocalChatSession,
  isUnsentDraftLabel,
  summarizeLocalChatSession,
} from "./localChatIndex";
import type { ChatSession } from "../stores/chatStore";

export function normalizeProjectPath(path: string | null | undefined): string | null {
  let normalized = path?.trim();
  if (!normalized) return null;
  while (normalized.length > 1 && /[\\/]$/.test(normalized) && !/^[A-Za-z]:[\\/]$/.test(normalized)) {
    normalized = normalized.slice(0, -1);
  }
  return normalized;
}

export function projectPathMatches(
  sessionProjectPath: string | null | undefined,
  requestedProjectPath: string | null | undefined
): boolean {
  if (requestedProjectPath === undefined) return true;
  if (requestedProjectPath === null) return sessionProjectPath == null;
  const requested = normalizeProjectPath(requestedProjectPath);
  const session = normalizeProjectPath(sessionProjectPath);
  return Boolean(requested && session && session === requested);
}

export const selectHistory = (sessions: Record<string, ChatSession>, projectPath?: string | null) =>
  Object.values(sessions)
    .filter(
      (s) =>
        isOpenLocalChatConversation(s) &&
        !isDisposableClosedLocalChatSession(s) &&
        (hasLocalChatUserMessage(s) || isUnsentDraftLabel(s.label)) &&
        projectPathMatches(s.projectPath, projectPath)
    )
    .map(summarizeLocalChatSession)
    .sort(compareLocalChatSessionRecency);

export function newestSession(
  sessions: Record<string, ChatSession>,
  path?: string | null,
  match: (session: ChatSession) => boolean = () => true
) {
  let latest: ChatSession | undefined;
  for (const s of Object.values(sessions)) {
    if (!isOpenLocalChatConversation(s) || !projectPathMatches(s.projectPath, path) || !match(s)) continue;
    if (!latest || compareLocalChatSessionRecency(s, latest) < 0) latest = s;
  }
  return latest;
}
