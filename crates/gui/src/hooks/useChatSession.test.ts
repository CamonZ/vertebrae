import * as persistence from "../query/localChatPersistence";
import { useProviderSettingsStore } from "../stores/providerSettingsStore";
import { lookupChat } from "../stores/chatStore";
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type LocalChatHarnessInfo } from "../bindings";
import { useChatStandbyStore } from "../stores/chatStandbyStore";
import { useChatStore } from "../stores/chatStore";
import { useComposerDraftStore } from "../stores/composerDraftStore";
import { initialProviderReplayState } from "../stores/providerReplay";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";
import { clearPersistedLocalChatSessions } from "../query/localChatPersistence";
import { useChatSession } from "./useChatSession";

const codex: LocalChatHarnessInfo = {
  harness: "codex",
  label: "Codex",
  available: true,
  unavailable_reason: null,
  default_model_id: "gpt-test",
  default_reasoning_effort: null,
  models: [
    {
      id: "gpt-test",
      label: "Test",
      supported_speed_tier_ids: ["default", "fast"]
    }
  ],
  speed_tiers: [
    { id: "default", label: "Standard", is_default: true },
    { id: "fast", label: "Fast", is_default: false }
  ],
  reasoning_efforts: [],
  permission_modes: [],
  personality_options: [],
  supports_resume: true
};

function conversation(path: string, tier?: string) {
  const id = useChatStore.getState().openSession("Conversation", path);
  useChatStore.getState().setSessionHarness(id, "codex");
  useChatStore.getState().setSessionSelectedModel(id, "gpt-test");
  useChatStore.getState().setProviderResumeId(id, path);
  if (tier) useChatStore.getState().setSessionSpeedTier(id, tier);
  return id;
}

let fetchCatalog: ReturnType<typeof mockCatalog>;
function mockCatalog() {
  return vi.spyOn(commands, "getSupportedLocalChatHarnesses");
}
beforeEach(() => {
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useChatStore.setState({ sessions: {}, activeSessionId: null });
  useLocalChatDefaultsStore.setState({ defaults: {}, defaultProvider: null });
  fetchCatalog = mockCatalog().mockResolvedValue({
    status: "ok",
    data: {
      default_harness: "codex",
      default_provider: "openai",
      harnesses: [codex],
      providers: []
    }
  });
});
afterEach(() => vi.restoreAllMocks());

describe("composer conversation speed", () => {
  it.each(["fast", "default"])("preserves %s after reopening despite opposite global defaults", async (tier) => {
    const id = conversation("/repo/reopen", tier);
    const opposite = tier === "fast" ? "default" : "fast";
    useLocalChatDefaultsStore.setState({
      defaults: { openai: { speedTier: opposite } }
    });
    vi.spyOn(commands, "loadLocalChatSessionReplay").mockResolvedValue({
      status: "ok",
      data: {
        events: [],
        cache_key: "revision",
        next_cursor: null,
        has_more: false
      }
    });
    useChatStore.setState({ sessions: {}, activeSessionId: null });
    useChatStore.getState().openSession("Reopen", "/repo/reopen");
    const other = conversation("/repo/other", opposite);
    const { result, rerender } = renderHook(({ sessionId }) => useChatSession(sessionId), {
      initialProps: { sessionId: id }
    });
    await waitFor(() => {
      expect(result.current.speedTiers).toHaveLength(2);
    });
    expect(result.current.selectedSpeedTier).toBe(tier);
    rerender({ sessionId: other });
    expect(result.current.selectedSpeedTier).toBe(opposite);
    rerender({ sessionId: id });
    expect(result.current.selectedSpeedTier).toBe(tier);
  });

  it("keeps legacy speed unknown and waits for initial recovery before resume", async () => {
    const id = conversation("/repo/legacy");
    useLocalChatDefaultsStore.setState({
      defaults: { openai: { speedTier: "fast" } }
    });
    const session = lookupChat(id);
    if (!session) throw new Error("Missing session");
    useChatStore.setState({
      sessions: {
        [id]: { ...session, providerReplay: initialProviderReplayState(1) }
      }
    });
    const { result } = renderHook(() => useChatSession(id));
    await waitFor(() => {
      expect(result.current.speedTiers).toHaveLength(2);
    });
    expect(result.current.selectedSpeedTier).toBeUndefined();
    expect(result.current.shouldStartOrResume).toBe(false);
    act(() => {
      useChatStore.setState({ sessions: { [id]: session } });
    });
    expect(result.current.selectedSpeedTier).toBeUndefined();
    expect(result.current.shouldStartOrResume).toBe(true);
  });
});

describe("a session standing by for a draft", () => {
  it("prewarms once under Strict Mode and releases the standby on unmount", async () => {
    useChatStandbyStore.getState().reset();
    useComposerDraftStore.setState({ bySession: {} });
    const id = useChatStore.getState().openSession("Draft", "/repo/draft");
    useChatStore.getState().setSessionHarness(id, "codex");
    const launch = vi.spyOn(commands, "prewarmLocalChatSession").mockResolvedValue({ status: "ok", data: true });
    const stop = vi.spyOn(commands, "releaseLocalChatStandby").mockResolvedValue({ status: "ok", data: null });
    const hook = renderHook(() => useChatSession(id), { reactStrictMode: true });
    await waitFor(() => {
      expect(hook.result.current.speedTiers).toHaveLength(2);
    });
    expect(launch).not.toHaveBeenCalled();
    act(() => {
      hook.result.current.setInputValue("hello");
    });
    await waitFor(() => {
      expect(launch).toHaveBeenCalledTimes(1);
    });
    hook.unmount();
    await waitFor(() => {
      expect(stop).toHaveBeenCalledTimes(1);
    });
  });
});

describe("shared provider settings", () => {
  it("shares the catalog between panes and refreshes once per settings revision", async () => {
    const first = conversation("/first");
    const second = conversation("/second");
    const a = renderHook(() => useChatSession(first));
    const b = renderHook(() => useChatSession(second));
    await waitFor(() => {
      expect(a.result.current.speedTiers).toHaveLength(2);
      expect(b.result.current.speedTiers).toHaveLength(2);
    });
    expect(fetchCatalog).toHaveBeenCalledTimes(1);
    act(() => {
      useProviderSettingsStore.getState().changed();
    });
    await waitFor(() => {
      expect(fetchCatalog).toHaveBeenCalledTimes(2);
    });
  });
  it("pins the active pane until its backend detaches", async () => {
    const id = conversation("/active");
    useChatStore.getState().setBackendSessionId(id, "live");
    const { result } = renderHook(() => useChatSession(id));
    await waitFor(() => {
      expect(result.current.speedTiers).toHaveLength(2);
    });
    act(() => {
      useProviderSettingsStore.getState().changed();
    });
    expect(fetchCatalog).toHaveBeenCalledTimes(1);
    act(() => {
      useChatStore.getState().setBackendSessionId(id, null);
    });
    await waitFor(() => {
      expect(fetchCatalog).toHaveBeenCalledTimes(2);
    });
  });
  it("does not restore model preferences again on every draft keystroke", async () => {
    const id = useChatStore.getState().openSession("Draft", "/typing");
    useChatStore.getState().setSessionHarness(id, "codex");
    const read = vi.spyOn(persistence, "loadLastUsedLocalChatModelId");
    const { result } = renderHook(() => useChatSession(id));
    await waitFor(() => {
      expect(result.current.speedTiers).toHaveLength(2);
    });
    expect(read).toHaveBeenCalled();
    read.mockClear();
    for (const text of ["a", "ab", "abc"]) {
      act(() => {
        result.current.setInputValue(text);
      });
      expect(result.current.inputValue).toBe(text);
    }
    expect(read).not.toHaveBeenCalled();
    expect(fetchCatalog).toHaveBeenCalledTimes(1);
  });
});
