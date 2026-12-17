import { isOpenLocalChatConversation } from "./localChatDiscussion";
import {
  compareLocalChatSessionRecency,
  hasLocalChatUserMessage,
  isDisposableClosedLocalChatSession,
  summarizeLocalChatSession,
} from "./localChatIndex";
import type { ChatSession } from "../stores/chatStore";

export function normalizeProjectPath(path: string | null | undefined): string | null {
  const trimmed = path?.trim();
  if (!trimmed) return null;

  let normalized = trimmed;
  while (normalized.length > 1 && /[\\/]$/.test(normalized) && !/^[A-Za-z]:[\\/]$/.test(normalized)) {
    normalized = normalized.slice(0, -1);
  }
  return normalized;
}

export function projectPathMatches(
  sessionProjectPath: string | null | undefined,
  requestedProjectPath: string | null | undefined
): boolean {
  // `undefined` means the caller intentionally requested an unfiltered list.
  // `null` is a real no-project bucket: it may reuse no-project chats, but it
  // must never match a chat captured under a different project path.
  if (requestedProjectPath === undefined) return true;
  if (requestedProjectPath === null) {
    return sessionProjectPath === undefined || sessionProjectPath === null;
  }
  const normalizedRequestedPath = normalizeProjectPath(requestedProjectPath);
  const normalizedSessionPath = normalizeProjectPath(sessionProjectPath);
  if (!normalizedRequestedPath || !normalizedSessionPath) return false;
  return normalizedSessionPath === normalizedRequestedPath;
}

export function selectHistory(sessions: Record<string, ChatSession>, projectPath?: string | null) {
  return Object.values(sessions)
    .filter(
      (session) =>
        isOpenLocalChatConversation(session) &&
        !isDisposableClosedLocalChatSession(session) &&
        hasLocalChatUserMessage(session) &&
        projectPathMatches(session.projectPath, projectPath)
    )
    .map(summarizeLocalChatSession)
    .sort(compareLocalChatSessionRecency);
}

export function newestSession(
  sessions: Record<string, ChatSession>,
  path?: string | null,
  match: (session: ChatSession) => boolean = () => true
) {
  let latest: ChatSession | undefined;
  for (const session of Object.values(sessions)) {
    if (!isOpenLocalChatConversation(session) || !projectPathMatches(session.projectPath, path) || !match(session))
      continue;
    if (!latest || compareLocalChatSessionRecency(session, latest) < 0) latest = session;
  }
  return latest;
}
