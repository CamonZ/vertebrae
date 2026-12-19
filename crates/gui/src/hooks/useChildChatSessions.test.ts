import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands } from "../bindings";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { initialProviderReplayState } from "../chat/replay";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { useChildChatSessions } from "./useChildChatSessions";

type DiscoverRes = Awaited<ReturnType<typeof commands.discoverLocalChatChildSessions>>;

const root: ChatSession = {
  backendSessionId: null,
  id: "root",
  label: "Root",
  harness: "codex",
  status: "open",
  messages: [],
  providerResumeId: "root-thread",
  projectPath: "/fixture",
  lifecycle: "streaming",
};

const child = (id: string, active: boolean | null) => ({
  provider_resume_id: id,
  spawn_tool_call_id: `spawn-${id}`,
  label: id,
  is_active: active,
});

const deferred = () => {
  let resolve!: (value: DiscoverRes) => void;
  const promise = new Promise<DiscoverRes>((done) => { resolve = done; });
  return { promise, resolve };
};

const flush = (ms?: number) => act(async () => { if (ms !== undefined) await vi.advanceTimersByTimeAsync(ms); });
const getSession = (id: string): ChatSession | undefined => useChatStore.getState().sessions[id];

describe("child chat sessions", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.useFakeTimers();
    useChatStore.setState({ sessions: { root }, activeSessionId: "root", paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null } });
  });
  afterEach(() => { vi.restoreAllMocks(); vi.useRealTimers(); });

  it.each(["codex", "claude"] as const)("polls selected/live %s conversations without sweeping 400 idle histories", async (harness) => {
    const histories = Object.fromEntries(
      Array.from({ length: 400 }, (_, i) => [
        `history-${String(i)}`,
        { ...root, id: `history-${String(i)}`, harness, lifecycle: "idle" as const, projectPath: `/unrelated/${String(i)}`, providerResumeId: `old-${String(i)}` },
      ])
    );
    useChatStore.setState({ sessions: { ...histories, root: { ...root, harness } } });
    const discover = vi.spyOn(commands, "discoverLocalChatChildSessions").mockResolvedValue({ status: "ok", data: [] });
    const { rerender, unmount } = renderHook(({ enabled }) => useChildChatSessions("history", enabled), { initialProps: { enabled: true } });
    await flush();
    await flush(30_000);
    expect(discover.mock.calls.every(([input]) => input.provider_resume_id === "root-thread")).toBe(true);
    expect(discover.mock.calls.length).toBeGreaterThan(1);
    rerender({ enabled: false });
    const count = discover.mock.calls.length;
    await flush(60_000);
    expect(discover).toHaveBeenCalledTimes(count);
    unmount();
  });

  it("retains historical outlines, refreshes selected history, and stops polling unselected idle sessions after terminal pass", async () => {
    useChatStore.setState({
      sessions: { root: { ...root, lifecycle: "idle" }, other: { ...root, id: "other", providerResumeId: "other-thread", lifecycle: "idle", projectPath: "/other" } },
    });
    const discover = vi.spyOn(commands, "discoverLocalChatChildSessions").mockImplementation((input) =>
      Promise.resolve({ status: "ok", data: input.provider_resume_id === "root-thread" ? [child("known", false)] : [] })
    );
    const { result, unmount } = renderHook(() => useChildChatSessions("history", true));
    await flush();
    discover.mockClear();
    act(() => { useChatStore.setState({ activeSessionId: "other" }); });
    await flush(0);
    expect(discover.mock.calls.map(([i]) => i.provider_resume_id)).toEqual(["other-thread"]);
    expect(result.current.get("root")?.at(0)?.threadId).toBe("known");
    unmount();

    discover.mockReset().mockResolvedValue({ status: "ok", data: [] });
    useChatStore.setState({ sessions: { root }, activeSessionId: null });
    renderHook(() => useChildChatSessions("terminal", true));
    await flush();
    act(() => { useChatStore.setState({ sessions: { root: { ...root, lifecycle: "idle" } } }); });
    await flush(0);
    expect(discover).toHaveBeenCalledTimes(2);
    await flush(60_000);
    expect(discover).toHaveBeenCalledTimes(2);
  });

  it("serializes uncancellable invokes across disable/re-enable and discards late discovery on close", async () => {
    const first = deferred();
    const discover = vi.spyOn(commands, "discoverLocalChatChildSessions")
      .mockImplementationOnce(() => first.promise)
      .mockResolvedValue({ status: "ok", data: [] });
    const { rerender, result } = renderHook(({ enabled }) => useChildChatSessions("root", enabled), { initialProps: { enabled: true } });
    await flush();
    rerender({ enabled: false });
    rerender({ enabled: true });
    await flush();
    expect(discover).toHaveBeenCalledTimes(1);
    await act(async () => { first.resolve({ status: "ok", data: [child("retired", true)] }); await Promise.resolve(); });
    expect(discover).toHaveBeenCalledTimes(2);
    expect(result.current.get("root")).toEqual([]);
    expect(useChatStore.getState().sessions["local-chat-codex-retired"]).toBeUndefined();

    const late = deferred();
    discover.mockReturnValueOnce(late.promise);
    rerender({ enabled: false });
    await act(async () => { late.resolve({ status: "ok", data: [child("late", true)] }); await Promise.resolve(); });
    expect(vi.getTimerCount()).toBe(0);
  });

  it("discovers nested children without replaying parent, clears activity, and keeps deleted children suppressed", async () => {
    let active = true;
    const discover = vi.spyOn(commands, "discoverLocalChatChildSessions").mockImplementation((input) =>
      Promise.resolve({
        status: "ok",
        data: input.provider_resume_id === "root-thread" ? [child("worker", active)] : input.provider_resume_id === "worker" ? [child("nested", false)] : [],
      })
    );
    const replay = vi.spyOn(commands, "loadLocalChatSessionReplay");
    vi.spyOn(commands, "deleteLocalChatAnnotations").mockResolvedValue({ status: "ok", data: null });
    const { result, unmount } = renderHook(() => useChildChatSessions("root", true));
    await flush();
    expect(result.current.get("root")).toMatchObject([{ threadId: "worker", isWorking: true, depth: 0 }, { threadId: "nested", isWorking: false, depth: 1 }]);
    expect(replay).not.toHaveBeenCalled();
    expect(getSession("local-chat-codex-nested")?.providerParentResumeId).toBe("worker");

    active = false;
    await flush(3000);
    expect(result.current.get("root")?.at(0)?.isWorking).toBe(false);

    await act(async () => { await useChatStore.getState().deleteLocalSession("local-chat-codex-worker"); });
    await flush(3000);
    expect(useChatStore.getState().sessions["local-chat-codex-worker"]).toBeUndefined();
    expect(useChatStore.getState().sessions["local-chat-codex-nested"]).toBeUndefined();
    expect(result.current.get("root")).toEqual([]);

    unmount();
    const calls = discover.mock.calls.length;
    await vi.advanceTimersByTimeAsync(6000);
    expect(discover).toHaveBeenCalledTimes(calls);
  });

  it("handles transient/persistent failures with backoff, deduplicated warnings, and preserves siblings on cycle/error", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const discover = vi.spyOn(commands, "discoverLocalChatChildSessions").mockRejectedValue(new Error("unreadable"));
    const { unmount } = renderHook(() => useChildChatSessions("root", true));
    await flush();
    expect(discover).toHaveBeenCalledTimes(1);
    await flush(3000);
    expect(discover).toHaveBeenCalledTimes(2);
    await flush(3000);
    expect(discover).toHaveBeenCalledTimes(2);
    await flush(3000);
    expect(discover).toHaveBeenCalledTimes(3);
    expect(warn).toHaveBeenCalledTimes(1);
    unmount();

    discover.mockReset().mockImplementation((input) => {
      if (input.provider_resume_id === "broken") return Promise.reject(new Error("unreadable"));
      return Promise.resolve({
        status: "ok",
        data: input.provider_resume_id === "root-thread" ? [child("broken", false), child("good", false)] : [child("root-thread", false)],
      });
    });
    const { result } = renderHook(() => useChildChatSessions("root", true));
    await flush();
    expect(result.current.get("root")?.map((r) => r.threadId)).toContain("good");
    expect(discover).toHaveBeenCalledTimes(3);
  });

  it("does not retire slow scan on token change, preserves live Claude activity, and loads missing assignment once", async () => {
    const slow = deferred();
    const discover = vi.spyOn(commands, "discoverLocalChatChildSessions").mockImplementation((input) =>
      input.provider_resume_id === "root-thread" ? slow.promise : Promise.resolve({ status: "ok", data: [] })
    );
    const { result, rerender, unmount } = renderHook(({ token }) => useChildChatSessions(token, true), { initialProps: { token: "t0" } });
    await flush();
    rerender({ token: "t1" });
    rerender({ token: "t2" });
    await act(async () => { slow.resolve({ status: "ok", data: [child("worker", true)] }); await Promise.resolve(); });
    expect(result.current.get("root")?.at(0)?.threadId).toBe("worker");
    expect(discover.mock.calls.filter(([i]) => i.provider_resume_id === "root-thread")).toHaveLength(1);
    unmount();

    useChatStore.setState({ sessions: { root: { ...root, harness: "claude", lifecycle: "idle" } } });
    const cid = useChatStore.getState().ensureProviderThreadSession({ harness: "claude", providerResumeId: "worker", ownerSessionId: "root" });
    useChatStore.getState().setProviderChildActivity(cid, true, "turn-1");
    let finished = false;
    discover.mockImplementation((i) => Promise.resolve({ status: "ok", data: i.provider_resume_id === "root-thread" ? [child("worker", finished ? false : null)] : [] }));
    const claude = renderHook(() => useChildChatSessions("root", true));
    await flush();
    expect(claude.result.current.get("root")?.at(0)?.isWorking).toBe(true);
    finished = true;
    await flush(3000);
    expect(claude.result.current.get("root")?.at(0)?.isWorking).toBe(false);
    claude.unmount();

    useChatStore.setState({ sessions: { root: { ...root, backendSessionId: "live-owner", lifecycle: "idle" } } });
    const wid = useChatStore.getState().ensureProviderThreadSession({ harness: "codex", providerResumeId: "worker", ownerSessionId: "root" });
    const existing = getSession(wid);
    if (existing) {
      useChatStore.setState((s) => ({
        sessions: { ...s.sessions, [wid]: { ...existing, providerReplay: { ...initialProviderReplayState(123), kind: "loaded", paging: { kind: "complete" }, error: null, cacheKey: "header-only" } } },
        paneLayout: { ...EMPTY_WORKSPACE, order: [{ id: "pane", sessionId: wid }], activeId: "pane" },
      }));
    }
    discover.mockImplementation((i) => Promise.resolve({ status: "ok", data: i.provider_resume_id === "root-thread" ? [child("worker", true)] : [] }));
    const replay = vi.spyOn(commands, "loadLocalChatSessionReplay").mockResolvedValue({
      status: "ok",
      data: {
        cache_key: "assignment-ready",
        next_cursor: null,
        has_more: false,
        events: [JSON.stringify({ version: 1, event_id: "a", stream_id: "s", sequence: 1, timestamp: "2026-01-01T00:00:00Z", semantics: "snapshot", correlation: { thread_id: "worker" }, type: "turn_input", data: { thread_id: "worker", content: "Assigned prompt", provenance: "agent" } })],
      },
    });
    renderHook(() => useChildChatSessions("root", true));
    await flush();
    expect(replay).toHaveBeenCalledTimes(1);
    expect(getSession(wid)?.messages).toContainEqual(expect.objectContaining({ kind: "user", text: "Assigned prompt" }));
    await flush(3000);
    expect(replay).toHaveBeenCalledTimes(1);
  });
});
