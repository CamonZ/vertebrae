import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands } from "../bindings";
import { createLocalSession } from "../chat/openChat";
import { queryClient } from "../query/queryClient";
import { useChatStore } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import { useChatSession } from "./useChatSession";

describe("useChatSession standby prewarm on restore", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    queryClient.clear();
    useChatStore.setState(useChatStore.getInitialState());
    useUIStore.setState(useUIStore.getInitialState());
    vi.spyOn(commands, "getSupportedLocalChatHarnesses").mockResolvedValue({
      status: "ok",
      data: {
        default_harness: "claude",
        default_provider: "claude",
        providers: [
          {
            id: "claude",
            harness: "claude",
            label: "Claude",
            available: true,
            unavailable_reason: null,
            custom: false,
            default_model_id: "claude-sonnet",
            models: [{ id: "claude-sonnet", label: "Sonnet" }],
          },
        ],
        harnesses: [
          {
            harness: "claude",
            label: "Claude",
            available: true,
            unavailable_reason: null,
            default_model_id: "claude-sonnet",
            models: [{ id: "claude-sonnet", label: "Sonnet" }],
            default_reasoning_effort: null,
            reasoning_efforts: [],
            speed_tiers: [],
            supports_resume: true,
          },
        ],
      },
    });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    queryClient.clear();
  });

  it("does not prewarm an agent for a restored draft until the user edits the composer", async () => {
    const session = {
      ...createLocalSession("Restored chat", "/repo"),
      id: "sess-restored",
      harness: "claude" as const,
      providerResumeId: "resume-123",
    };
    useChatStore.setState({ sessions: { [session.id]: session } });
    // Simulate a draft restored from SQLite before mount.
    useUIStore.getState().setDraft(session.id, "restored unsent draft");

    const prewarm = vi.spyOn(commands, "prewarmLocalChatSession").mockResolvedValue({
      status: "ok",
      data: true,
    });

    const { result } = renderHook(() => useChatSession(session.id));

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1000);
    });
    expect(prewarm).not.toHaveBeenCalled();

    // User editing the composer re-enables standby prewarm.
    act(() => {
      result.current.setInputValue("restored unsent draft!");
    });
    await act(async () => {
      await vi.advanceTimersByTimeAsync(500);
    });
    expect(prewarm).toHaveBeenCalled();
  });
});
