import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { commands, type LocalChatSessionIndexEntry } from "../bindings";
import { queryClient } from "../query/queryClient";
import { applyCatalogEntries, readSessions, useSaveFailure, useSessionHistory } from "../query/localChatSessionQueries";
import type { ChatSession } from "../stores/chatStore";
import {
  clearLastUsedLocalChatModelId,
  hydrateLocalChatSessionIndex,
  isLocalChatSessionCleared,
  latestPersisted,
  listPersistedLocalChatSessions,
  loadLastUsedLocalChatModelId,
  loadPersistedLocalChatSession,
  markLocalChatSessionCleared,
  persistLastUsedLocalChatModelId,
  persistLocalChatSession,
  refreshLocalChatSessionIndex,
  removePersistedLocalChatSession,
  retryCatalogSave,
  toIndexEntry,
} from "../query/localChatPersistence";

const ok = <T>(data: T) => ({ status: "ok" as const, data });
const chat = (id: string, patch: Partial<ChatSession> = {}): ChatSession => ({
  id,
  label: id,
  projectPath: "/a",
  harness: "claude",
  status: "open",
  backendSessionId: "live",
  messages: [],
  providerResumeId: id,
  updatedAt: "2026-01-01T00:00:00Z",
  ...patch,
});
const row = (id: string, patch?: Partial<ChatSession>) => toIndexEntry(chat(id, patch));

beforeEach(() => {
  localStorage.clear();
  queryClient.clear();
  vi.spyOn(commands, "loadLocalChatSessionIndex").mockResolvedValue(ok([]));
  vi.spyOn(commands, "loadLocalChatQueues").mockResolvedValue(ok([]));
  vi.spyOn(commands, "saveLocalChatSessionIndex").mockResolvedValue(ok(null));
});

afterEach(async () => {
  await retryCatalogSave();
  vi.restoreAllMocks();
  queryClient.clear();
});

it("shares a load across project filters and observes remote moves and deletions", async () => {
  const load = vi.spyOn(commands, "loadLocalChatSessionIndex").mockResolvedValue(ok([row("a"), row("b", { projectPath: "/b" })]));
  const { result, rerender } = renderHook((path: string) => useSessionHistory(path), { initialProps: "/a/" });
  await waitFor(() => { expect(result.current?.map((s) => s.id)).toEqual(["a"]); });
  rerender("/b");
  expect(result.current?.map((s) => s.id)).toEqual(["b"]);
  applyCatalogEntries([{ id: "a", session: row("a", { projectPath: "/b" }) }, { id: "b", session: null }]);
  await waitFor(() => { expect(result.current?.map((s) => s.id)).toEqual(["a"]); });
  expect(load).toHaveBeenCalledOnce();
});

it("preserves local edits across a failed save, CDC and retry", async () => {
  const save = vi.spyOn(commands, "saveLocalChatSessionIndex").mockRejectedValueOnce(new Error("locked"));
  const { result } = renderHook(() => useSaveFailure("local"));
  expect(await persistLocalChatSession(chat("local"))).toBe(false);
  await waitFor(() => { expect(result.current).toBe(true); });
  applyCatalogEntries([{ id: "local", session: null }]);
  expect(latestPersisted()?.id).toBe("local");
  expect(await retryCatalogSave()).toBe(true);
  await waitFor(() => { expect(result.current).toBe(false); });
  expect(save.mock.calls.at(-1)?.[0].changedIds).toEqual(["local"]);
  applyCatalogEntries([{ id: "local", session: null }]);
  expect(readSessions()).toEqual({});
});

it("sends only edited conversations even when the cache contains unrelated rows", async () => {
  await persistLocalChatSession(chat("other"));
  await persistLocalChatSession(chat("edited"));
  const request = vi.mocked(commands).saveLocalChatSessionIndex.mock.calls.at(-1)?.[0];
  expect(request?.changedIds).toEqual(["edited"]);
  expect(request?.sessions.map((session) => session.id)).toEqual(["edited"]);
  const saves = vi.mocked(commands).saveLocalChatSessionIndex.mock.calls.length;
  await retryCatalogSave();
  expect(vi.mocked(commands).saveLocalChatSessionIndex.mock.calls).toHaveLength(saves);
});

it("does not acknowledge an edit made during an earlier write", async () => {
  const save = vi.spyOn(commands, "saveLocalChatSessionIndex");
  let finish = () => {};
  save.mockImplementationOnce(() => new Promise((resolve) => { finish = () => { resolve(ok(null)); }; }));
  const first = persistLocalChatSession(chat("a"));
  await waitFor(() => { expect(save).toHaveBeenCalledOnce(); });
  const second = persistLocalChatSession(chat("a", { title: "edited" }));
  applyCatalogEntries([{ id: "a", session: null }]);
  finish();
  await Promise.all([first, second]);
  expect(save.mock.calls.map(([input]) => input.sessions[0]?.title)).toEqual([null, "edited"]);
});

it("preserves a concurrent edit and deletion and ignores a retired recovery", async () => {
  await persistLocalChatSession(chat("a"));
  await persistLocalChatSession(chat("b"));
  const recover = vi.spyOn(commands, "recoverLocalChatSessionIndex");
  let finish: (rows: LocalChatSessionIndexEntry[]) => void = () => {};
  recover.mockImplementation(() => new Promise((resolve) => { finish = (rows) => { resolve(ok(rows)); }; }));
  const read = refreshLocalChatSessionIndex(() => true);
  await waitFor(() => { expect(recover).toHaveBeenCalledOnce(); });
  await persistLocalChatSession(chat("a", { title: "edited" }));
  removePersistedLocalChatSession("b");
  finish([row("b"), row("c")]);
  await read;
  expect(readSessions()).toMatchObject({ a: { title: "edited" }, c: { id: "c" } });
  expect(loadPersistedLocalChatSession("b")).toBeNull();

  let active = true;
  const retired = refreshLocalChatSessionIndex(() => active);
  await waitFor(() => { expect(recover).toHaveBeenCalledTimes(2); });
  active = false;
  finish([]);
  expect(await retired).toBeNull();
  expect(readSessions()).toHaveProperty("c");
});

it("retains durable and named chats and only the newest automatic placeholder per project", async () => {
  const placeholder = { providerResumeId: null, label: "New Chat" };
  vi.mocked(commands).loadLocalChatSessionIndex.mockResolvedValue(
    ok([
      row("older", placeholder),
      row("newer", { ...placeholder, updatedAt: "2026-01-01T00:00:00.123Z" }),
      row("other", { ...placeholder, projectPath: "/b" }),
      row("named", { providerResumeId: null }),
      row("durable", { label: "New Chat" }),
      row("closed", { status: "closed" }),
    ])
  );
  await hydrateLocalChatSessionIndex();
  expect(Object.keys(readSessions()).sort()).toEqual(["closed", "durable", "named", "newer", "other"]);
  expect(listPersistedLocalChatSessions("/a").map((s) => s.id)).toEqual(["durable"]);
  expect(latestPersisted("/a")?.id).toBe("newer");
  expect(vi.mocked(commands).saveLocalChatSessionIndex.mock.calls).toHaveLength(0);
  vi.spyOn(commands, "recoverLocalChatSessionIndex").mockResolvedValue(ok([
    row("older", placeholder),
    row("newer", { ...placeholder, updatedAt: "2026-01-01T00:00:00.123Z" }),
  ]));
  const recovered = await refreshLocalChatSessionIndex(() => true);
  expect(recovered).toHaveProperty("older");
  expect(Object.keys(readSessions())).toEqual(["newer"]);
  expect(vi.mocked(commands).saveLocalChatSessionIndex.mock.calls).toHaveLength(0);
});

it("keeps transcripts and runtime state out of shared metadata and honors explicit clears", async () => {
  const message = { kind: "user" as const, text: "private", timestamp: "2026-01-01T00:00:00Z" };
  await persistLocalChatSession(chat("a", { messages: [message], lifecycle: "streaming" }));
  const saved = vi.mocked(commands).saveLocalChatSessionIndex.mock.calls.at(0)?.[0];
  expect(saved?.sessions[0]).toMatchObject({ messageCount: 1, lifecycle: "idle" });
  expect(JSON.stringify(saved)).not.toContain("private");
  expect(loadPersistedLocalChatSession("a")?.backendSessionId).toBeNull();
  markLocalChatSessionCleared("a");
  expect(isLocalChatSessionCleared("a")).toBe(true);
  expect(readSessions()).toEqual({});
  await persistLocalChatSession(chat("a"));
  expect(isLocalChatSessionCleared("a")).toBe(false);
});

it("restores ACP transcripts separately and retires pending questions", async () => {
  vi.mocked(commands).loadLocalChatSessionIndex.mockResolvedValue(ok([row("a", { harness: "acp", messageCount: 1 })]));
  vi.spyOn(commands, "loadAcpTranscript").mockResolvedValue(ok([{ kind: "user_question", status: "pending" }]));
  await hydrateLocalChatSessionIndex();
  expect(loadPersistedLocalChatSession("a")?.messages).toMatchObject([{ kind: "user_question", status: "unavailable" }]);
});

it("hydrates SQLite WAL ACP ChatMessage payloads with camelCase fields", async () => {
  vi.mocked(commands).loadLocalChatSessionIndex.mockResolvedValue(ok([row("acp-wal", { harness: "acp", messageCount: 5 })]));
  vi.spyOn(commands, "loadAcpTranscript").mockResolvedValue(
    ok([
      { kind: "user", text: "first turn", timestamp: "2026-01-01T00:00:00Z" },
      { kind: "assistant", text: "reply", timestamp: "2026-01-01T00:00:01Z", turnId: "turn-1", itemId: "item-1" },
      { kind: "tool_call", toolId: "tool-1", toolName: "edit", input: "{}", timestamp: "2026-01-01T00:00:02Z" },
      { kind: "tool_result", toolId: "tool-1", result: "ok", isError: false, timestamp: "2026-01-01T00:00:03Z" },
      { kind: "file_edit", toolId: "tool-1", status: "completed", changes: [{ path: "src/lib.rs", kind: "modify", diff: null }], timestamp: "2026-01-01T00:00:04Z" },
    ])
  );
  await hydrateLocalChatSessionIndex();
  expect(loadPersistedLocalChatSession("acp-wal")?.messages).toEqual([
    { kind: "user", text: "first turn", timestamp: "2026-01-01T00:00:00Z" },
    { kind: "assistant", text: "reply", timestamp: "2026-01-01T00:00:01Z", turnId: "turn-1", itemId: "item-1" },
    { kind: "tool_call", toolId: "tool-1", toolName: "edit", input: "{}", timestamp: "2026-01-01T00:00:02Z" },
    { kind: "tool_result", toolId: "tool-1", result: "ok", isError: false, timestamp: "2026-01-01T00:00:03Z" },
    { kind: "file_edit", toolId: "tool-1", status: "completed", changes: [{ path: "src/lib.rs", kind: "modify", diff: null }], timestamp: "2026-01-01T00:00:04Z" },
  ]);
});

it("remembers and clears the preferred model", () => {
  persistLastUsedLocalChatModelId("  preferred  ");
  expect(loadLastUsedLocalChatModelId()).toBe("preferred");
  clearLastUsedLocalChatModelId();
  expect(loadLastUsedLocalChatModelId()).toBeNull();
});

it.each(["recovery", "event"])("retries an offline edit in the corrected project after %s", async (source) => {
  const save = vi.spyOn(commands, "saveLocalChatSessionIndex").mockRejectedValueOnce(new Error("offline"));
  const edited = chat("moved", { label: "offline edit" });
  expect(await persistLocalChatSession(edited)).toBe(false);
  const corrected = row(edited.id, { projectPath: "/b" });
  if (source === "event") applyCatalogEntries([{ id: edited.id, session: corrected }]);
  else {
    vi.spyOn(commands, "recoverLocalChatSessionIndex").mockResolvedValue(ok([corrected]));
    await refreshLocalChatSessionIndex(() => true);
  }
  await retryCatalogSave();
  expect(latestPersisted("/a")).toBeUndefined();
  expect(latestPersisted("/b")).toMatchObject({ label: edited.label, id: edited.id });
  expect(save.mock.calls.at(-1)?.[0].sessions).toEqual([{ ...save.mock.calls.at(0)?.[0].sessions.at(0), projectPath: "/b" }]);
});

it("keeps a synced draft writable when it gains a transcript during duplicate cleanup", async () => {
  const draft = { label: "New Chat", harness: "codex" as const, providerResumeId: null };
  const remote = new Map<string, LocalChatSessionIndexEntry>();
  const deleted = new Set<string>();
  const save = vi.spyOn(commands, "saveLocalChatSessionIndex");
  let release = () => {};
  const delayed = new Promise<void>((resolve) => { release = resolve; });
  save.mockImplementation(async ({ sessions, deletedIds, changedIds }) => {
    if (changedIds?.includes("newer")) await delayed;
    // The catalog ignores subsequent edits to a tombstoned chat.
    for (const id of deletedIds ?? []) {
      remote.delete(id);
      deleted.add(id);
    }
    for (const session of sessions) {
      if (!deleted.has(session.id) && changedIds?.includes(session.id)) remote.set(session.id, session);
    }
    return ok(null);
  });
  vi.mocked(commands).loadLocalChatSessionIndex.mockImplementation(() => Promise.resolve(ok([...remote.values()])));
  await persistLocalChatSession(chat("original", draft));
  const cleanup = persistLocalChatSession(chat("newer", { ...draft, updatedAt: "2026-01-02T00:00:00Z" }));
  await waitFor(() => { expect(save).toHaveBeenCalledTimes(2); });
  expect(readSessions()).not.toHaveProperty("original");
  const populated = chat("original", {
    association: { ticketId: "ticket" },
    providerResumeId: "resume",
    messages: Array.from({ length: 946 }, () => ({ kind: "user", text: "fixture", timestamp: "2026-01-03T00:00:00Z" })),
  });
  const edit = persistLocalChatSession(populated);
  release();
  expect(await Promise.all([cleanup, edit])).toEqual([true, true]);
  queryClient.clear();
  await hydrateLocalChatSessionIndex();
  expect(listPersistedLocalChatSessions("/a")).toMatchObject([{
    id: "original", harness: "claude", providerResumeId: "resume", messageCount: 946, association: { ticketId: "ticket" },
  }]);
  expect(deleted.size).toBe(0);
  removePersistedLocalChatSession("original");
  await retryCatalogSave();
  queryClient.clear();
  await hydrateLocalChatSessionIndex();
  expect(deleted.has("original")).toBe(true);
  expect(readSessions()).not.toHaveProperty("original");
});
