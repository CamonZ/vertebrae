import { useEffect, useMemo, useRef, useState } from "react";
import { commands, type LocalChatHarnessKind } from "../bindings";
import { optionalPhase, phaseOf } from "../chat/chatSession";
import { providerReplayErrorMessage } from "../chat/replay";
import type { SpawnOutlineItem } from "../components/ChatWindow/sessionListUtils";
import { isLocalChatSessionCleared } from "../query/localChatPersistence";
import {
  getLocalChatLifecycle,
  isLocalChatLifecycleBusy,
  paneSessionIds,
  providerThreadSessionId,
  useChatStore,
  type ChatSession,
} from "../stores/chatStore";

const sessionById = (sessions: Record<string, ChatSession>, id: string): ChatSession | undefined =>
  Object.prototype.hasOwnProperty.call(sessions, id) ? sessions[id] : undefined;

let discoveryTail: Promise<unknown> = Promise.resolve();
function discoverWhenCurrent(
  input: Parameters<typeof commands.discoverLocalChatChildSessions>[0],
  retired: () => boolean
) {
  const result = discoveryTail.then(() => (retired() ? null : commands.discoverLocalChatChildSessions(input)));
  discoveryTail = result.catch(() => undefined);
  return result;
}

function visibleChildRows(rows: SpawnOutlineItem[], harness: LocalChatHarnessKind): SpawnOutlineItem[] {
  const blocked = new Set<string>();
  const deleted = (thread: string) =>
    blocked.has(thread) || isLocalChatSessionCleared(providerThreadSessionId(harness, thread));
  return rows.filter((row) => {
    if ((row.threadId && deleted(row.threadId)) || (row.parentThreadId && deleted(row.parentThreadId))) {
      if (row.threadId) blocked.add(row.threadId);
      return false;
    }
    return true;
  });
}

function collectPollTargets(previousBusy: ReadonlySet<string>) {
  const state = useChatStore.getState();
  const selected = new Set(paneSessionIds(state.paneLayout.order));
  if (state.activeSessionId) selected.add(state.activeSessionId);
  for (const id of [...selected]) {
    const owner = sessionById(state.sessions, id)?.providerChild?.ownerSessionId;
    if (owner) selected.add(owner);
  }
  const all = Object.values(state.sessions);
  const busyIds = new Set(
    all
      .filter((s) => s.providerChild?.active === true || isLocalChatLifecycleBusy(getLocalChatLifecycle(s)))
      .map((s) => s.providerChild?.ownerSessionId ?? s.id)
  );
  const sessions = all.filter(
    (s) => s.status === "open" && Boolean(s.providerResumeId) && (selected.has(s.id) || busyIds.has(s.id) || previousBusy.has(s.id))
  );
  return { sessions, busyIds, liveAtStart: new Map(all.map((s) => [s.id, s.updatedAt])) };
}

type VisitFn = (h: LocalChatHarnessKind, id: string, path: string | null | undefined, anc: ReadonlySet<string>) => Promise<SpawnOutlineItem[]>;

function toOutlineRow(
  harness: LocalChatHarnessKind,
  resumeId: string,
  child: { provider_resume_id: string; spawn_tool_call_id: string | null; label: string; is_active: boolean | null }
): SpawnOutlineItem {
  return {
    id: `${harness}:${child.provider_resume_id}`,
    spawnId: child.spawn_tool_call_id ?? child.provider_resume_id,
    threadId: child.provider_resume_id,
    parentThreadId: resumeId,
    label: child.label,
    detail: "",
    ...(child.is_active === null ? {} : { isWorking: child.is_active }),
    depth: 0,
  };
}

const isSkippedChild = (harness: LocalChatHarnessKind, childResumeId: string, lineage: ReadonlySet<string>): boolean =>
  lineage.has(`${harness}:${childResumeId}`) || isLocalChatSessionCleared(providerThreadSessionId(harness, childResumeId));

async function appendChildRow(
  rows: SpawnOutlineItem[],
  ctx: { harness: LocalChatHarnessKind; resumeId: string; projectPath: string | null | undefined; lineage: ReadonlySet<string>; visit: VisitFn; onError: (error: unknown) => void },
  child: { provider_resume_id: string; spawn_tool_call_id: string | null; label: string; is_active: boolean | null }
): Promise<void> {
  if (rows.length >= 2048) throw new Error("Child discovery exceeds its row budget");
  rows.push(toOutlineRow(ctx.harness, ctx.resumeId, child));
  try {
    const nested = await ctx.visit(ctx.harness, child.provider_resume_id, ctx.projectPath, ctx.lineage);
    if (rows.length + nested.length > 2048) throw new Error("Child discovery exceeds its row budget");
    rows.push(...nested.map((r) => ({ ...r, depth: (r.depth ?? 0) + 1 })));
  } catch (error) {
    ctx.onError(error);
  }
}

async function fetchChildRows(
  harness: LocalChatHarnessKind,
  resumeId: string,
  projectPath: string | null | undefined,
  lineage: ReadonlySet<string>,
  retired: () => boolean,
  visit: VisitFn,
  onError: (error: unknown) => void
): Promise<SpawnOutlineItem[]> {
  const result = await discoverWhenCurrent(
    { session_id: `${harness}:${resumeId}`, harness, provider_resume_id: resumeId, project_path: projectPath ?? null, created_at: null, cursor: null, limit: null },
    retired
  );
  if (retired() || !result) return [];
  if (result.status === "error") throw new Error(providerReplayErrorMessage(result.error));
  if (result.data.length > 2048) throw new Error("Child discovery exceeds its row budget");
  const rows: SpawnOutlineItem[] = [];
  if (isLocalChatSessionCleared(providerThreadSessionId(harness, resumeId))) return rows;
  const ctx = { harness, resumeId, projectPath, lineage, visit, onError };
  for (const child of result.data) {
    if (!isSkippedChild(harness, child.provider_resume_id, lineage)) await appendChildRow(rows, ctx, child);
  }
  return rows;
}

function createVisitor(retired: () => boolean, onError: (error: unknown) => void): VisitFn {
  const discovered = new Map<string, Promise<SpawnOutlineItem[]>>();
  const visit: VisitFn = (harness, resumeId, projectPath, ancestors) => {
    const key = `${harness}:${resumeId}`;
    if (ancestors.has(key) || retired() || isLocalChatSessionCleared(providerThreadSessionId(harness, resumeId))) return Promise.resolve([]);
    const cached = discovered.get(key);
    if (cached) return cached;
    if (discovered.size >= 256 || ancestors.size >= 32) return Promise.reject(new Error("Child discovery exceeds its conversation/depth budget"));
    const pending = fetchChildRows(harness, resumeId, projectPath, new Set([...ancestors, key]), retired, visit, onError);
    discovered.set(key, pending);
    return pending;
  };
  return visit;
}

function clearStaleChildActivity(childId: string, liveAtStart: ReadonlyMap<string, string | undefined>): void {
  const child = sessionById(useChatStore.getState().sessions, childId);
  if (child?.providerChild?.active === true && liveAtStart.has(childId) && child.updatedAt === liveAtStart.get(childId)) {
    useChatStore.getState().setProviderChildActivity(childId, false);
  }
}

function syncDiscoveredChild(session: ChatSession, row: SpawnOutlineItem, liveAtStart: ReadonlyMap<string, string | undefined>): void {
  if (!row.threadId) return;
  const childId = useChatStore.getState().ensureProviderThreadSession({
    harness: session.harness,
    providerResumeId: row.threadId,
    projectPath: session.projectPath ?? null,
    providerId: session.providerId ?? null,
    label: row.label,
    ownerSessionId: session.id,
    ...(row.parentThreadId ? { providerParentResumeId: row.parentThreadId } : {}),
  });
  if (row.isWorking === false) clearStaleChildActivity(childId, liveAtStart);
}

function mergeOutlines(previous: Map<string, SpawnOutlineItem[]>, next: Map<string, SpawnOutlineItem[]>) {
  const merged = new Map(previous);
  for (const [id, rows] of next) {
    merged.delete(id);
    merged.set(id, rows);
  }
  const sessions = useChatStore.getState().sessions;
  for (const id of merged.keys()) if (!sessionById(sessions, id)) merged.delete(id);
  let bytes = 0;
  let count = 0;
  for (const [id, rows] of [...merged].reverse()) {
    const size = JSON.stringify(rows).length * 2;
    if (count >= 128 || bytes + size > 8 * 1024 * 1024) merged.delete(id);
    else {
      bytes += size;
      count += 1;
    }
  }
  return JSON.stringify([...merged]) === JSON.stringify([...previous]) ? previous : merged;
}

function shouldRefreshPaneChild(selected: ChatSession, owner: ChatSession | undefined): boolean {
  if (phaseOf(selected).backend) return false;
  const needsAssignment = !selected.messages.some((m) => m.kind === "user");
  return !optionalPhase(owner)?.backend || selected.providerReplay?.kind !== "loaded" || needsAssignment;
}

function refreshVisibleChildPanes(next: ReadonlyMap<string, SpawnOutlineItem[]>): void {
  const state = useChatStore.getState();
  const discovered = new Set([...next.values()].flat().map((r) => r.threadId).filter(Boolean));
  for (const paneSessionId of paneSessionIds(state.paneLayout.order)) {
    const selected = sessionById(state.sessions, paneSessionId);
    if (!selected?.providerResumeId || !discovered.has(selected.providerResumeId)) continue;
    const ownerId = selected.providerChild?.ownerSessionId;
    if (shouldRefreshPaneChild(selected, ownerId ? sessionById(state.sessions, ownerId) : undefined)) {
      state.refreshProviderThreadSession(selected.id);
    }
  }
}

function applyLiveChild(merged: Map<string, SpawnOutlineItem[]>, session: ChatSession): void {
  const child = session.providerChild;
  if (!child || !session.providerResumeId) return;
  const rows = merged.get(child.ownerSessionId) ?? [];
  const index = rows.findIndex((r) => r.threadId === session.providerResumeId);
  const existing = index >= 0 ? rows.at(index) : undefined;
  if (existing) {
    const isWorking = child.active ?? existing.isWorking;
    rows[index] = isWorking === undefined ? existing : { ...existing, isWorking };
  } else {
    rows.push({ id: session.id, spawnId: session.providerResumeId, threadId: session.providerResumeId, label: session.title || session.label, detail: "", isWorking: child.active === true });
  }
  merged.set(child.ownerSessionId, rows);
}

function mergeLiveChildOutlines(outlines: ReadonlyMap<string, SpawnOutlineItem[]>): Map<string, SpawnOutlineItem[]> {
  const sessions = useChatStore.getState().sessions;
  const merged = new Map<string, SpawnOutlineItem[]>();
  for (const [id, rows] of outlines) {
    const session = sessionById(sessions, id);
    if (session) merged.set(id, visibleChildRows(rows, session.harness));
  }
  for (const session of Object.values(sessions)) applyLiveChild(merged, session);
  return merged;
}

async function pollSessions(
  sessions: ChatSession[],
  liveAtStart: ReadonlyMap<string, string | undefined>,
  retired: () => boolean,
  onError: (error: unknown) => void
): Promise<Map<string, SpawnOutlineItem[]>> {
  const visit = createVisitor(retired, onError);
  const next = new Map<string, SpawnOutlineItem[]>();
  for (const session of sessions) {
    if (retired() || !session.providerResumeId) break;
    try {
      const rows = await visit(session.harness, session.providerResumeId, session.projectPath, new Set());
      const cur = sessionById(useChatStore.getState().sessions, session.id);
      if (!cur || cur.providerResumeId !== session.providerResumeId || cur.harness !== session.harness || cur.projectPath !== session.projectPath) continue;
      const visible = visibleChildRows(rows, session.harness);
      next.set(session.id, visible);
      for (const row of visible) syncDiscoveredChild(session, row, liveAtStart);
    } catch (error) {
      onError(error);
    }
  }
  return next;
}

function nextPollDelay(failed: boolean, failures: number, busyIds: ReadonlySet<string>, sessions: ChatSession[], next: ReadonlyMap<string, SpawnOutlineItem[]>): number {
  if (failed) return Math.min(3000 * 2 ** (failures - 1), 30000);
  const busy = busyIds.size > 0 || sessions.some((s) => isLocalChatLifecycleBusy(getLocalChatLifecycle(s))) || [...next.values()].some((rows) => rows.some((r) => r.isWorking));
  return busy ? 3000 : 15000;
}

export function useChildChatSessions(sessionToken: string, enabled: boolean): ReadonlyMap<string, SpawnOutlineItem[]> {
  const [outlines, setOutlines] = useState<Map<string, SpawnOutlineItem[]>>(() => new Map());
  const previousBusy = useRef(new Set<string>());
  const wake = useRef<() => void>(() => undefined);
  const liveToken = useChatStore(
    (s) =>
      Object.values(s.sessions)
        .map((c) =>
          c.providerChild
            ? `${c.id}:${String(c.providerChild.active)}:${c.providerChild.turnId ?? ""}`
            : `${c.id}:${String(c.providerChildrenStopped ?? false)}:${getLocalChatLifecycle(c)}:${c.providerResumeId ?? ""}`
        )
        .join("\0") + `:${s.activeSessionId ?? ""}:${paneSessionIds(s.paneLayout.order).join(",")}`
  );

  useEffect(() => { wake.current(); }, [sessionToken, liveToken]);

  useEffect(() => {
    if (!enabled) return;
    const ctrl = { retired: false, running: false, pendingWake: false, failures: 0, timer: undefined as ReturnType<typeof setTimeout> | undefined };
    const isRetired = () => ctrl.retired;
    const reported = new Set<string>();
    const diagnostic = (error: unknown) => {
      const msg = error instanceof Error ? error.message : String(error);
      if (!reported.has(msg) && reported.size < 64) {
        console.warn("Could not discover child chat sessions", error);
        reported.add(msg);
      }
    };
    const refresh = async () => {
      if (ctrl.running || isRetired()) return;
      ctrl.running = true;
      try {
        const { sessions, busyIds, liveAtStart } = collectPollTargets(previousBusy.current);
        previousBusy.current = busyIds;
        const pass = { failed: false };
        const next = await pollSessions(sessions, liveAtStart, isRetired, (error) => { pass.failed = true; diagnostic(error); });
        if (isRetired()) return;
        setOutlines((prev) => mergeOutlines(prev, next));
        refreshVisibleChildPanes(next);
        ctrl.failures = pass.failed ? Math.min(ctrl.failures + 1, 5) : 0;
        if (!pass.failed) reported.clear();
        ctrl.timer = setTimeout(() => void refresh(), nextPollDelay(pass.failed, ctrl.failures, busyIds, sessions, next));
      } finally {
        ctrl.running = false;
        if (ctrl.pendingWake && !isRetired()) {
          ctrl.pendingWake = false;
          clearTimeout(ctrl.timer);
          ctrl.timer = setTimeout(() => void refresh(), 0);
        }
      }
    };
    wake.current = () => {
      if (isRetired()) return;
      if (ctrl.running) { ctrl.pendingWake = true; return; }
      clearTimeout(ctrl.timer);
      ctrl.timer = setTimeout(() => void refresh(), 0);
    };
    void refresh();
    return () => { ctrl.retired = true; wake.current = () => undefined; clearTimeout(ctrl.timer); };
  }, [enabled]);

  return useMemo(() => { void liveToken; return mergeLiveChildOutlines(outlines); }, [outlines, liveToken]);
}
