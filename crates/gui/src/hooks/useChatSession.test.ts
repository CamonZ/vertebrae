import { useUIStore } from "../stores/uiStore";
import * as persistence from "../query/localChatPersistence";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type LocalChatHarnessInfo } from "../bindings";
import { initialProviderReplayState } from "../chat/replay";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";
import { clearPersistedLocalChatSessions } from "../query/localChatPersistence";
import { useChatSession } from "./useChatSession";

const codex: LocalChatHarnessInfo = {
  harness: "codex", label: "Codex", available: true, unavailable_reason: null, default_model_id: "gpt-test",
  default_reasoning_effort: null, models: [{ id: "gpt-test", label: "Test", supported_speed_tier_ids: ["default", "fast"] }],
  speed_tiers: [{ id: "default", label: "Standard", is_default: true }, { id: "fast", label: "Fast", is_default: false }],
  reasoning_efforts: [], permission_modes: [], personality_options: [], supports_resume: true,
};

function conversation(path: string, tier?: string) {
  const s = useChatStore.getState();
  const id = s.openSession("Conversation", path);
  s.setSessionHarness(id, "codex");
  s.setSessionSelectedModel(id, "gpt-test");
  s.setProviderResumeId(id, path);
  if (tier) s.setSessionSpeedTier(id, tier);
  return id;
}

const spyCatalog = () => vi.spyOn(commands, "getSupportedLocalChatHarnesses");
let fetchCatalog: ReturnType<typeof spyCatalog>;
beforeEach(() => {
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useChatStore.setState({ sessions: {}, activeSessionId: null });
  useLocalChatDefaultsStore.setState({ defaults: {}, defaultProvider: null });
  fetchCatalog = spyCatalog().mockResolvedValue({
    status: "ok", data: { default_harness: "codex", default_provider: "openai", harnesses: [codex], providers: [] },
  });
});
afterEach(() => { vi.restoreAllMocks(); });

describe("useChatSession", () => {
  it.each(["fast", "default"])("preserves %s speed tier after reopening despite opposite global defaults", async (tier) => {
    const id = conversation("/repo/reopen", tier);
    const opposite = tier === "fast" ? "default" : "fast";
    useLocalChatDefaultsStore.setState({ defaults: { openai: { speedTier: opposite } } });
    vi.spyOn(commands, "loadLocalChatSessionReplay").mockResolvedValue({ status: "ok", data: { events: [], cache_key: "revision", next_cursor: null, has_more: false } });
    useChatStore.setState({ sessions: {}, activeSessionId: null });
    useChatStore.getState().openSession("Reopen", "/repo/reopen");
    const other = conversation("/repo/other", opposite);
    const { result, rerender } = renderHook(({ sessionId }) => useChatSession(sessionId), { initialProps: { sessionId: id } });
    await waitFor(() => { expect(result.current.speedTiers).toHaveLength(2); });
    expect(result.current.selectedSpeedTier).toBe(tier);
    rerender({ sessionId: other });
    expect(result.current.selectedSpeedTier).toBe(opposite);
    rerender({ sessionId: id });
    expect(result.current.selectedSpeedTier).toBe(tier);
  });

  it("keeps legacy speed unknown, waits for recovery, and prewarms/releases standby once under Strict Mode", async () => {
    const id = conversation("/repo/legacy");
    useLocalChatDefaultsStore.setState({ defaults: { openai: { speedTier: "fast" } } });
    const session = lookupChat(id);
    if (!session) throw new Error("Missing session");
    useChatStore.setState({ sessions: { [id]: { ...session, providerReplay: initialProviderReplayState(1) } } });
    const legacy = renderHook(() => useChatSession(id));
    await waitFor(() => { expect(legacy.result.current.speedTiers).toHaveLength(2); });
    expect([legacy.result.current.selectedSpeedTier, legacy.result.current.shouldStartOrResume]).toEqual([undefined, false]);
    act(() => { useChatStore.setState({ sessions: { [id]: session } }); });
    expect([legacy.result.current.selectedSpeedTier, legacy.result.current.shouldStartOrResume]).toEqual([undefined, true]);
    legacy.unmount();

    useUIStore.getState().resetChatStandby();
    useUIStore.setState({ chatViews: { ...useUIStore.getState().chatViews, drafts: {} } });
    const draftId = useChatStore.getState().openSession("Draft", "/repo/draft");
    useChatStore.getState().setSessionHarness(draftId, "codex");
    const launch = vi.spyOn(commands, "prewarmLocalChatSession").mockResolvedValue({ status: "ok", data: true });
    const stop = vi.spyOn(commands, "releaseLocalChatStandby").mockResolvedValue({ status: "ok", data: null });
    const hook = renderHook(() => useChatSession(draftId), { reactStrictMode: true });
    await waitFor(() => { expect(hook.result.current.speedTiers).toHaveLength(2); });
    expect(launch).not.toHaveBeenCalled();
    act(() => { hook.result.current.setInputValue("hello"); });
    await waitFor(() => { expect(launch).toHaveBeenCalledTimes(1); });
    hook.unmount();
    await waitFor(() => { expect(stop).toHaveBeenCalledTimes(1); });
  });

  it("shares catalog across panes, pins active backend until detach, and avoids re-reading model prefs on keystrokes", async () => {
    const a = renderHook(() => useChatSession(conversation("/first")));
    const b = renderHook(() => useChatSession(conversation("/second")));
    await waitFor(() => { expect(a.result.current.speedTiers).toHaveLength(2); expect(b.result.current.speedTiers).toHaveLength(2); });
    expect(fetchCatalog).toHaveBeenCalledTimes(1);
    act(() => { useUIStore.getState().changed(); });
    await waitFor(() => { expect(fetchCatalog).toHaveBeenCalledTimes(2); });
    a.unmount();
    b.unmount();

    const active = conversation("/active");
    useChatStore.getState().setBackendSessionId(active, "live");
    const pinned = renderHook(() => useChatSession(active));
    await waitFor(() => { expect(pinned.result.current.speedTiers).toHaveLength(2); });
    const beforePin = fetchCatalog.mock.calls.length;
    act(() => { useUIStore.getState().changed(); });
    expect(fetchCatalog).toHaveBeenCalledTimes(beforePin);
    act(() => { useChatStore.getState().setBackendSessionId(active, null); });
    await waitFor(() => { expect(fetchCatalog).toHaveBeenCalledTimes(beforePin + 1); });
    pinned.unmount();

    const draftId = useChatStore.getState().openSession("Draft", "/typing");
    useChatStore.getState().setSessionHarness(draftId, "codex");
    const read = vi.spyOn(persistence, "loadLastUsedLocalChatModelId");
    const typing = renderHook(() => useChatSession(draftId));
    await waitFor(() => { expect(typing.result.current.speedTiers).toHaveLength(2); });
    expect(read).toHaveBeenCalled();
    read.mockClear();
    const beforeTyping = fetchCatalog.mock.calls.length;
    for (const text of ["a", "ab", "abc"]) {
      act(() => { typing.result.current.setInputValue(text); });
      expect(typing.result.current.inputValue).toBe(text);
    }
    expect(read).not.toHaveBeenCalled();
    expect(fetchCatalog).toHaveBeenCalledTimes(beforeTyping);
  });
});
