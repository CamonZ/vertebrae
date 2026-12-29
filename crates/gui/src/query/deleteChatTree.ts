import { phaseOf } from "../chat/chatSession";
import { forgetCommentDrafts } from "../dictation/drafts";
import { useUIStore } from "../stores/uiStore";
import { commands, type LocalChatHarnessKind } from "../bindings";
import type { ChatSession } from "../stores/chatStore";
import { forgetChatView } from "../stores/uiSelectors";
import {
  allPersistedLocalChatSessions,
  hydrateLocalChatSessionIndex,
  markLocalChatSessionCleared,
} from "./localChatPersistence";

type Thread = Pick<ChatSession, "id" | "harness" | "providerResumeId" | "projectPath">;
type Sessions = Record<string, ChatSession>;

function indexChildren(sessions: Sessions) {
  const children = new Map<string, Set<string>>();
  function add(parent: string, id: string) {
    const ids = children.get(parent) ?? new Set<string>();
    ids.add(id);
    children.set(parent, ids);
  }
  for (const session of Object.values(sessions)) {
    if (session.providerChild) add(session.providerChild.ownerSessionId, session.id);
    if (session.providerParentResumeId)
      add(providerThreadSessionId(session.harness, session.providerParentResumeId), session.id);
  }
  return children;
}

function descendants(roots: Iterable<string>, sessions: Sessions) {
  const children = indexChildren(sessions);
  const ids = new Set(roots);
  for (const id of ids) {
    const session = lookup(sessions, id);
    if (session?.providerResumeId)
      ids.add(providerThreadSessionId(session.harness, session.providerResumeId));
    for (const child of children.get(id) ?? []) ids.add(child);
  }
  return ids;
}

async function discover(thread: Thread) {
  if (!thread.providerResumeId || typeof commands.discoverLocalChatChildSessions !== "function") return [];
  const result = await commands.discoverLocalChatChildSessions({
    session_id: thread.id,
    harness: thread.harness,
    provider_resume_id: thread.providerResumeId,
    project_path: thread.projectPath ?? null,
    created_at: null,
    cursor: null,
    limit: null,
  });
  if (result.status === "error") throw new Error(result.error.message);
  return result.data.map((child) => ({
    ...thread,
    id: providerThreadSessionId(thread.harness, child.provider_resume_id),
    providerResumeId: child.provider_resume_id,
  }));
}

async function cleanup(id: string) {
  markLocalChatSessionCleared(id);
  forgetChatView(id);
  useUIStore.getState().clearSession(id);
  useUIStore.getState().setDraft(id, "");
  forgetCommentDrafts(id);
  if (typeof commands.deleteLocalChatAnnotations !== "function") return;
  const result = await commands.deleteLocalChatAnnotations(id);
  if (result.status === "error") throw new Error(result.error.message);
}

export async function deleteChatTree(
  root: string,
  runtime: () => Sessions,
  remove: (ids: Set<string>) => void,
  close?: (session: ChatSession) => Promise<void>
) {
  const known = { ...allPersistedLocalChatSessions(), ...runtime() };
  const removed = new Set<string>();
  const closed = new Set<string>();
  const queue = new Map<string, Thread>();
  const pending: Promise<void>[] = [];
  const errors: unknown[] = [];
  const record = (error: unknown) => {
    errors.push(error);
  };

  function closeRuntime(session: ChatSession | undefined) {
    if (!session || !close) return;
    const { backend } = phaseOf(session);
    if (!backend || closed.has(backend)) return;
    closed.add(backend);
    pending.push(close(session).catch(record));
  }

  function detach(roots: Iterable<string>) {
    const ids = descendants(roots, known);
    const live = runtime();
    for (const id of ids) {
      if (removed.has(id)) continue;
      removed.add(id);
      pending.push(cleanup(id).catch(record));
      closeRuntime(lookup(live, id));
      const thread = lookup(known, id);
      if (thread?.providerResumeId)
        queue.set(providerThreadSessionId(thread.harness, thread.providerResumeId), thread);
    }
    if (Object.keys(live).some((id) => ids.has(id))) remove(ids);
  }

  detach([root]);
  await hydrateLocalChatSessionIndex();
  Object.assign(known, allPersistedLocalChatSessions(), runtime());
  detach(removed);
  for (const thread of queue.values()) {
    const children = await discover(thread).catch(record);
    if (!children) continue;
    for (const child of children) queue.set(child.id, child);
    detach(children.map((child) => child.id));
  }
  await Promise.all(pending);
  if (errors.length) throw new Error(`Chat tree cleanup failed (${String(errors.length)} errors)`);
}

export function providerThreadSessionId(harness: LocalChatHarnessKind, providerResumeId: string): string {
  const safeResumeId =
    providerResumeId
      .trim()
      .replace(/[^a-zA-Z0-9_-]+/g, "_")
      .replace(/^_+|_+$/g, "") || "thread";
  return `local-chat-${harness}-${safeResumeId}`;
}

function lookup(sessions: Partial<Sessions>, id: string) {
  return sessions[id];
}
