import { phaseOf } from "../chat/chatSession";
import { commands, type JsonValue } from "../bindings";
import type { ChatMessage, ChatSession } from "../stores/chatStore";

const writes = new Map<string, Promise<boolean>>();
const failedWrites = new Set<string>();
const recoveries = new Map<string, Promise<void>>();
const optionalCommands = () => commands as Partial<typeof commands>;

export function writeAcpTranscript(id: string, messages: ChatMessage[]): Promise<boolean> {
  const save = optionalCommands().saveAcpTranscript;
  if (!save) return Promise.resolve(true);
  const write = (writes.get(id) ?? Promise.resolve(true))
    .then(async () => {
      const snapshot = JSON.parse(JSON.stringify(messages)) as JsonValue[];
      const attempts = messages.length ? 1 : 2;
      for (let attempt = 0; attempt < attempts; attempt += 1) {
        try {
          if ((await save(id, snapshot)).status === "ok") {
            failedWrites.delete(id);
            return true;
          }
        } catch {
          // Keep transcript text out of diagnostics.
        }
      }
      if (messages.length) failedWrites.add(id);
      console.warn("Could not save local ACP transcript", id);
      return false;
    })
    .finally(() => {
      if (writes.get(id) === write) writes.delete(id);
    });
  writes.set(id, write);
  return write;
}

export function persistAcpTranscript(
  id: string,
  previous: ChatMessage[] | undefined,
  messages: ChatMessage[]
): Promise<boolean> {
  if (
    messages.length &&
    (failedWrites.has(id) ||
      previous?.length !== messages.length ||
      messages.some((message, index) => message !== previous[index]))
  ) {
    return writeAcpTranscript(id, messages);
  }
  return writes.get(id) ?? Promise.resolve(true);
}

export const resetAcpTranscriptRetries = () => {
  failedWrites.clear();
};

export async function readAcpTranscript(id: string): Promise<JsonValue[] | null> {
  const load = optionalCommands().loadAcpTranscript;
  if (!load) return null;
  await writes.get(id);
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
