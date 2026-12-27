import { isReviewDiscussion } from "../chat/chatSession";
import { normalizeProjectPath } from "../utils/localChatCatalog";
export * from "../utils/localChatPersistence";
import {
  readIndex,
  sessionCatalog,
  setSaveFailed,
  catalogSession,
  hasCatalog,
  type Sessions,
  readSessions,
  replaceSessions,
  resetCatalog,
} from "./localChatCatalog";
export {
  latestPersisted,
  listPersistedLocalChatSessions,
  readSessions as allPersistedLocalChatSessions,
} from "./localChatCatalog";
import { writeLocalChatQueue } from "../utils/localChatQueueStorage";
import { unwrapCommand } from "./commandResult";
import { commands, type LocalChatSessionIndexEntry } from "../bindings";
import type { ChatSession } from "../stores/chatStore";
import {
  serializeSession,
  toIndexEntry,
  normalizeLocalChatSession,
  isDisposableClosedLocalChatSession,
  compareLocalChatSessionRecency,
  discussedChatIds,
  isDefaultEmptyLocalChatSession,
} from "../utils/localChatIndex";
const MODEL_STORAGE_KEY = "local-chat-model:last-used:v1";
const CLEARED_KEY_PREFIX = "local-chat-session-cleared:v1:";
const optionalCommands = (): Partial<typeof commands> => commands;
const pendingDeletedIds = new Set<string>();

const pendingChangedIds = new Map<string, ChatSession>();
let indexSavePromise: Promise<boolean> | null = null;
let indexSaveQueued = false;

function sameIndexEntry(a: ChatSession, b: ChatSession): boolean {
  return JSON.stringify(toIndexEntry(a)) === JSON.stringify(toIndexEntry(b));
}

/**
 * Apply one durably merged catalog entry. Returns the visible session, `null`
 * for a remote deletion, or `undefined` when the entry must not be applied:
 * the cache is not hydrated yet (recovery will read it) or a local edit or
 * deletion of the same chat is still pending (the local intent wins).
 */
export function applyRemoteLocalChatSession(
  sessionId: string,
  raw: LocalChatSessionIndexEntry | null,
  batch?: Record<string, ChatSession>
): ChatSession | null | undefined {
  const sessions = batch ?? readSessions();
  const result = mergeCatalogEntry(sessions, sessionId, raw);
  if (!batch && result !== undefined) replaceSessions(sessions, true);
  return result;
}

function mergeCatalogEntry(
  sessions: Record<string, ChatSession>,
  sessionId: string,
  raw: LocalChatSessionIndexEntry | null
): ChatSession | null | undefined {
  if (!hasCatalog() || pendingDeletedIds.has(sessionId) || isLocalChatSessionCleared(sessionId)) {
    return undefined;
  }

  const local = Object.prototype.hasOwnProperty.call(sessions, sessionId) ? sessions[sessionId] : undefined;
  if (raw === null) {
    if (!local || pendingChangedIds.has(sessionId)) return undefined;
    clearSessionFiles(local);
    Reflect.deleteProperty(sessions, sessionId);
    return null;
  }

  const session = reconcileSession(sessionId, raw, local);
  if (!session) return undefined;

  sessions[sessionId] = session;
  return session;
}

function reconcileSession(id: string, raw: LocalChatSessionIndexEntry, local?: ChatSession) {
  const session = normalizeLocalChatSession(raw);
  if (session?.id !== id) return undefined;

  if (pendingChangedIds.has(id)) {
    if (!local) return undefined;
    const moved = rebaseProject(local, session);
    return moved === local ? undefined : moved;
  }

  restoreLocalContent(session, local);
  return session;
}

function rebaseProject(local: ChatSession, remote?: ChatSession): ChatSession {
  const path = normalizeProjectPath(remote?.projectPath);
  if (!path || path === normalizeProjectPath(local.projectPath)) return local;

  const moved = { ...local, projectPath: path };
  pendingChangedIds.set(local.id, moved);
  void scheduleIndexSave();
  return moved;
}

function restoreLocalContent(session: ChatSession, local?: ChatSession) {
  if (session.harness === "acp" && local?.harness === "acp") session.messages = local.messages;
  if (local?.queuedMessages?.length) {
    session.queuedMessages = local.queuedMessages;
    session.queuePaused = true;
  }
}

function clearSessionFiles(session: ChatSession) {
  if (localQueues.has(session.id) || session.queuedMessages?.length) void writeQueue(session.id, null);
}

function writeSessions(sessions: Record<string, ChatSession>): Promise<boolean> {
  replaceSessions(sessions);
  return scheduleIndexSave();
}

// A draft can still be open in a pane while another draft is created.
// Evict only the cached placeholder. A catalog deletion is permanent and
// would reject a later transcript save from that pane, even across restarts.
function pruneDuplicateDrafts(sessions: Sessions): Sessions {
  const discussed = discussedChatIds(Object.values(sessions));
  const projects = new Set<string | null>();
  for (const session of Object.values(sessions).sort(compareLocalChatSessionRecency)) {
    if (session.status !== "open" || session.queuedMessages?.length || !isDefaultEmptyLocalChatSession(session, discussed)) continue;
    const project = normalizeProjectPath(session.projectPath);
    if (projects.has(project)) {
      Reflect.deleteProperty(sessions, session.id);
      pendingChangedIds.delete(session.id);
    }
    projects.add(project);
  }
  return sessions;
}

function scheduleIndexSave(): Promise<boolean> {
  indexSaveQueued = true;
  return (indexSavePromise ??= flushCatalog());
}

export const retryCatalogSave = scheduleIndexSave;

function acknowledge(changes: Map<string, ChatSession>) {
  for (const [id, value] of changes) if (pendingChangedIds.get(id) === value) pendingChangedIds.delete(id);
}

async function flushCatalog() {
  await Promise.resolve();
  try {
    const save = optionalCommands().saveLocalChatSessionIndex;
    if (!save) return true;
    if (!(await hydrateSessionIndexCache())) throw new Error("Chat catalog unavailable");
    while (indexSaveQueued) {
      indexSaveQueued = false;
      const changes = new Map(pendingChangedIds);
      const deletedIds = [...pendingDeletedIds];
      if (!changes.size && !deletedIds.length) continue;
      await unwrapCommand(
        save({
          // A stale window cannot replace other conversations on the daemon.
          sessions: Array.from(changes.values(), toIndexEntry),
          deletedIds,
          changedIds: [...changes.keys()],
        })
      );
      acknowledge(changes);
      for (const id of deletedIds) pendingDeletedIds.delete(id);
      setSaveFailed([...changes.keys(), ...deletedIds], false);
    }
    return true;
  } catch {
    setSaveFailed([...pendingChangedIds.keys(), ...pendingDeletedIds], true);
    return false;
  } finally {
    indexSaveQueued = false;
    indexSavePromise = null;
  }
}

// Catalog hydration can publish an older snapshot after a local queue write.
// Keep the latest nonempty queue until its ordered deletion is scheduled.
const localQueues = new Map<string, readonly string[]>();

function writeQueue(id: string, session: ChatSession | null) {
  if (session?.queuedMessages?.length) localQueues.set(id, session.queuedMessages);
  else localQueues.delete(id);
  return writeLocalChatQueue(
    id,
    session && {
      ...toIndexEntry(session),
      queuedMessages: session.queuedMessages ?? [],
    }
  );
}

export const { catalogOptions, hydrateSessionIndexCache } = sessionCatalog(loadCatalog);

export async function loadCatalog(signal: AbortSignal) {
  const { sessions: loaded, hydrated } = await readIndex("loadLocalChatSessionIndex");
  signal.throwIfAborted();
  const data = visibleSessions({ ...loaded, ...readSessions() });
  return { sessions: pruneDuplicateDrafts(data), hydrated };
}

function visibleSessions(sessions: Record<string, ChatSession>) {
  return Object.fromEntries(
    Object.entries(sessions).filter(([id]) => !pendingDeletedIds.has(id) && !isLocalChatSessionCleared(id))
  );
}

export async function hydrateLocalChatSessionIndex() {
  await hydrateSessionIndexCache();
  return { sessions: readSessions() };
}

export async function refreshLocalChatSessionIndex(
  isCurrent: () => boolean,
  command: "loadLocalChatSessionIndex" | "recoverLocalChatSessionIndex" = "recoverLocalChatSessionIndex",
) {
  await hydrateSessionIndexCache();
  await indexSavePromise;
  if (!isCurrent()) return null;

  const before = readSessions();
  const { sessions: merged, hydrated } = await readIndex(command);
  if (!isCurrent() || !hydrated) return null;

  const current: Partial<Record<string, ChatSession>> = readSessions();
  for (const id of new Set([...Object.keys(before), ...Object.keys(current)])) {
    const session = current[id];
    if (session === before[id] && !pendingChangedIds.has(id)) continue;
    if (session) merged[id] = rebaseProject(session, merged[id]);
    else Reflect.deleteProperty(merged, id);
  }

  const sessions = visibleSessions(merged);
  // Runtime recovery interprets missing IDs as deletions. Prune only the cache copy.
  replaceSessions(pruneDuplicateDrafts({ ...sessions }), true);
  return sessions;
}

export function loadPersistedLocalChatSession(sessionId: string): ChatSession | null {
  const session = catalogSession(sessionId);
  if (!session || session.discussion || isDisposableClosedLocalChatSession(session)) {
    return null;
  }
  return session;
}

export function persistLocalChatSession(session: ChatSession): Promise<boolean> {
  if (isReviewDiscussion(session)) return Promise.resolve(true);
  const sessions = readSessions();
  const previous = catalogSession(session.id);
  if (isDisposableClosedLocalChatSession(session)) {
    return removeSession(session.id);
  }

  const next = serializeSession(session, previous);
  const previousQueue = localQueues.get(next.id) ?? previous?.queuedMessages;
  const queue =
    previousQueue === next.queuedMessages
      ? true
      : writeQueue(next.id, next.queuedMessages?.length ? next : null);
  sessions[next.id] = next;
  const index = saveSession(sessions, next, previous);
  return Promise.all([index, queue]).then((results) => results.every(Boolean));
}

function saveSession(sessions: Sessions, next: ChatSession, previous?: ChatSession) {
  if (previous && sameIndexEntry(previous, next)) {
    replaceSessions(sessions);
    return indexSavePromise ?? true;
  }
  pendingDeletedIds.delete(next.id);
  pendingChangedIds.set(next.id, next);
  clearLocalChatSessionCleared(next.id);
  return writeSessions(pruneDuplicateDrafts(sessions));
}

function removeSession(id: string) {
  const sessions = readSessions();
  Reflect.deleteProperty(sessions, id);
  pendingChangedIds.delete(id);
  pendingDeletedIds.add(id);
  return Promise.all([
    writeSessions(sessions),
    // A locked index can leave the catalog behind the independent queue writes.
    writeQueue(id, null),
  ]).then((results) => results.every(Boolean));
}

export function removePersistedLocalChatSession(id: string) {
  void removeSession(id);
}

export function clearPersistedLocalChatSessions(): void {
  pendingChangedIds.clear();
  localQueues.clear();
  for (const session of Object.values(readSessions())) {
    pendingDeletedIds.add(session.id);
  }
  resetCatalog();
  void scheduleIndexSave();
}

function stored(key: string, value?: string | null) {
  try {
    if (value === null) localStorage.removeItem(key);
    else if (value !== undefined) localStorage.setItem(key, value);
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

export const loadLastUsedLocalChatModelId = () => stored(MODEL_STORAGE_KEY)?.trim() || null;
export function persistLastUsedLocalChatModelId(model: string) {
  if (model.trim()) stored(MODEL_STORAGE_KEY, model.trim());
}
export function clearLastUsedLocalChatModelId() {
  stored(MODEL_STORAGE_KEY, null);
}

export function markLocalChatSessionCleared(id: string) {
  removePersistedLocalChatSession(id);
  stored(CLEARED_KEY_PREFIX + id, "1");
}
export function isLocalChatSessionCleared(id: string) {
  return stored(CLEARED_KEY_PREFIX + id) !== null;
}
export function clearLocalChatSessionCleared(id: string) {
  stored(CLEARED_KEY_PREFIX + id, null);
}
export const LOCAL_CHAT_MODEL_STORAGE_KEY = MODEL_STORAGE_KEY;
