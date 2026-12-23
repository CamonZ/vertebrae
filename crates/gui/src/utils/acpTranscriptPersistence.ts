import { phaseOf } from "../chat/chatSession";
import { commands, type JsonValue } from "../bindings";
import type { ChatMessage, ChatSession } from "../stores/chatStore";

const recoveries = new Map<string, Promise<void>>();
const optionalCommands = () => commands as Partial<typeof commands>;

export async function readAcpTranscript(id: string): Promise<JsonValue[] | null> {
  const load = optionalCommands().loadAcpTranscript;
  if (!load) return null;
  try {
    const result = await load(id);
    if (result.status === "ok") return result.data;
  } catch {
    // A read failure must not hide the catalog row.
  }
  console.warn("Could not load local ACP transcript", id);
  return null;
}

function recoveryTarget(session: ChatSession) {
  const workingDir = session.discussion?.worktreePath ?? session.projectPath;
  if (!session.providerId || !session.providerResumeId || !workingDir) return null;
  if (phaseOf(session).backend || session.messages.length || !session.messageCount || recoveries.has(session.id)) {
    return null;
  }
  return { providerId: session.providerId, resumeId: session.providerResumeId, workingDir };
}

export function recoverAcpHistory(session: ChatSession, install: (messages: ChatMessage[]) => void) {
  const recover = optionalCommands().recoverAcpTranscript;
  const target = recover ? recoveryTarget(session) : null;
  if (!recover || !target) return;

  const recovery = recover(target.providerId, target.resumeId, target.workingDir)
    .then((result) => {
      if (recoveries.get(session.id) !== recovery || result.status !== "ok" || !result.data.length) return;
      const timestamp = session.createdAt ?? new Date().toISOString();
      install(result.data.map(({ user, text }) => ({ kind: user ? "user" : "assistant", text, timestamp })));
    })
    .catch(() => {
      console.warn("Could not recover ACP adapter history", session.id);
    })
    .finally(() => {
      if (recoveries.get(session.id) === recovery) recoveries.delete(session.id);
    });
  recoveries.set(session.id, recovery);
}

export const pendingAcpHistory = (sessionId: string) => recoveries.get(sessionId);

export const resetAcpHistoryRecovery = () => {
  recoveries.clear();
};
