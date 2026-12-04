import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type LocalChatHarnessInfo } from "../bindings";
import { useChatStandbyStore } from "../stores/chatStandbyStore";
import { useChatStore } from "../stores/chatStore";
import { useComposerDraftStore } from "../stores/composerDraftStore";
import { initialProviderReplayState } from "../stores/providerReplay";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";
import { clearPersistedLocalChatSessions } from "../utils/localChatPersistence";
import { useChatSession } from "./useChatSession";

vi.mock("./useLocalChat", () => ({
  useLocalChat: (id: string) => ({
    session: useChatStore((state) => state.sessions[id]),
    isActive: false,
  }),
}));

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
      supported_speed_tier_ids: ["default", "fast"],
    },
  ],
  speed_tiers: [
    { id: "default", label: "Standard", is_default: true },
    { id: "fast", label: "Fast", is_default: false },
  ],
  reasoning_efforts: [],
  permission_modes: [],
  personality_options: [],
  supports_resume: true,
};

function conversation(path: string, tier?: string) {
  const id = useChatStore.getState().openSession("Conversation", path);
  useChatStore.getState().setSessionHarness(id, "codex");
  useChatStore.getState().setSessionSelectedModel(id, "gpt-test");
  useChatStore.getState().setProviderResumeId(id, path);
  if (tier) useChatStore.getState().setSessionSpeedTier(id, tier);
  return id;
}

beforeEach(() => {
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useChatStore.setState({ sessions: {}, activeSessionId: null });
  useLocalChatDefaultsStore.setState({ defaults: {}, defaultProvider: null });
  vi.spyOn(commands, "getSupportedLocalChatHarnesses").mockResolvedValue({
    status: "ok",
    data: {
      default_harness: "codex",
      default_provider: "openai",
      harnesses: [codex],
      providers: [],
    },
  });
});
afterEach(() => vi.restoreAllMocks());

describe("composer conversation speed", () => {
  it.each(["fast", "default"])(
    "preserves %s after reopening despite opposite global defaults",
    async (tier) => {
      const id = conversation("/repo/reopen", tier);
      const opposite = tier === "fast" ? "default" : "fast";
      useLocalChatDefaultsStore.setState({
        defaults: { openai: { speedTier: opposite } },
      });
      vi.spyOn(commands, "loadLocalChatSessionReplay").mockResolvedValue({
        status: "ok",
        data: {
          events: [],
          cache_key: "revision",
          next_cursor: null,
          has_more: false,
        },
      });
      useChatStore.setState({ sessions: {}, activeSessionId: null });
      useChatStore.getState().openSession("Reopen", "/repo/reopen");
      const other = conversation("/repo/other", opposite);
      const { result, rerender } = renderHook(
        ({ sessionId }) => useChatSession(sessionId),
        { initialProps: { sessionId: id } }
      );
      await waitFor(() => expect(result.current.speedTiers).toHaveLength(2));
      expect(result.current.selectedSpeedTier).toBe(tier);
      rerender({ sessionId: other });
      expect(result.current.selectedSpeedTier).toBe(opposite);
      rerender({ sessionId: id });
      expect(result.current.selectedSpeedTier).toBe(tier);
    }
  );

  it("keeps legacy speed unknown and waits for initial recovery before resume", async () => {
    const id = conversation("/repo/legacy");
    useLocalChatDefaultsStore.setState({
      defaults: { openai: { speedTier: "fast" } },
    });
    const session = useChatStore.getState().sessions[id];
    useChatStore.setState({
      sessions: {
        [id]: { ...session, providerReplay: initialProviderReplayState(1) },
      },
    });
    const { result } = renderHook(() => useChatSession(id));
    await waitFor(() => expect(result.current.speedTiers).toHaveLength(2));
    expect(result.current.selectedSpeedTier).toBeUndefined();
    expect(result.current.shouldStartOrResume).toBe(false);
    act(() => useChatStore.setState({ sessions: { [id]: { ...session } } }));
    expect(result.current.selectedSpeedTier).toBeUndefined();
    expect(result.current.shouldStartOrResume).toBe(true);
  });
});

describe("a session standing by for a draft", () => {
  const SETTLE_MS = 250;
  let prewarm: ReturnType<typeof vi.spyOn>;
  let release: ReturnType<typeof vi.spyOn>;

  function draft() {
    const id = useChatStore.getState().openSession("Draft", "/repo/draft");
    useChatStore.getState().setSessionHarness(id, "codex");
    useChatStore.getState().setSessionSelectedModel(id, "gpt-test");
    return id;
  }

  const launches = () =>
    prewarm.mock.calls.map(([input]: [Record<string, unknown>]) => input);

  beforeEach(() => {
    useChatStandbyStore.getState().reset();
    useComposerDraftStore.setState({ bySession: {} });
    prewarm = vi
      .spyOn(commands, "prewarmLocalChatSession")
      .mockResolvedValue({ status: "ok", data: true });
    release = vi
      .spyOn(commands, "releaseLocalChatStandby")
      .mockResolvedValue({ status: "ok", data: null });
  });

  async function mounted(id: string) {
    const hook = renderHook(() => useChatSession(id), {
      reactStrictMode: true,
    });
    await waitFor(() => expect(hook.result.current.speedTiers).toHaveLength(2));
    vi.useFakeTimers();
    return hook;
  }
  afterEach(() => vi.useRealTimers());

  it("is asked for once a draft is written, not before", async () => {
    const id = draft();
    const { result } = await mounted(id);

    await act(() => vi.advanceTimersByTimeAsync(SETTLE_MS * 2));
    expect(prewarm).not.toHaveBeenCalled();

    act(() => result.current.setInputValue("hel"));
    act(() => result.current.setInputValue("hello"));
    await act(() => vi.advanceTimersByTimeAsync(SETTLE_MS - 1));
    expect(prewarm).not.toHaveBeenCalled();
    await act(() => vi.advanceTimersByTimeAsync(1));

    expect(launches()).toEqual([
      expect.objectContaining({
        chat_session_id: id,
        model_id: "gpt-test",
        initial_prompt: null,
      }),
    ]);
  });

  it("follows launch settings changed under the draft, once they settle", async () => {
    const id = draft();
    const { result } = await mounted(id);
    act(() => result.current.setInputValue("hello"));
    await act(() => vi.advanceTimersByTimeAsync(SETTLE_MS));

    act(() => useChatStore.getState().setSessionSpeedTier(id, "fast"));
    act(() => useChatStore.getState().setSessionPermissionMode(id, "plan"));
    await act(() => vi.advanceTimersByTimeAsync(SETTLE_MS));

    const [first, second, ...rest] = launches();
    expect(rest).toEqual([]);
    // The changed launch stands by under an id of its own.
    expect(second.backend_session_id).not.toBe(first.backend_session_id);
    expect(second).toEqual({
      ...first,
      backend_session_id: second.backend_session_id,
      speed_tier: "fast",
      permission_mode: "plan",
    });
  });

  it("is given up when its chat is left, and not while the draft is emptied", async () => {
    const id = draft();
    const { result, unmount } = await mounted(id);
    act(() => result.current.setInputValue("hello"));
    await act(() => vi.advanceTimersByTimeAsync(SETTLE_MS));

    // A send empties the draft before it takes the standby.
    act(() => result.current.setInputValue(""));
    await act(() => vi.advanceTimersByTimeAsync(SETTLE_MS));
    expect(release).not.toHaveBeenCalled();

    unmount();
    expect(release.mock.calls).toEqual([[id]]);
  });

  it("is not asked for by a draft left before its settings settle", async () => {
    const id = draft();
    const { result, unmount } = await mounted(id);
    act(() => result.current.setInputValue("hello"));

    unmount();
    await vi.advanceTimersByTimeAsync(SETTLE_MS * 2);

    expect(prewarm).not.toHaveBeenCalled();
    expect(release).not.toHaveBeenCalled();
  });
});
