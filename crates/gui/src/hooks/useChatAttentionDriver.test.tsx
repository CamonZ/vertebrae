import { useUIStore } from "../stores/uiStore";
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useChatStore, type ChatMessage, type ChatSession } from "../stores/chatStore";
import { useChatAttention } from "./useChatAttention";
import { planTurnAttention, useChatAttentionDriver } from "./useChatAttentionDriver";

const mockClassify = vi.fn<(...args: unknown[]) => Promise<unknown>>();
vi.mock("../bindings", () => ({ commands: { classifyChatTurnAttention: (...args: unknown[]) => mockClassify(...args) } }));

const ts = "2026-11-22T10:00:00.000Z";
const user = (text: string): ChatMessage => ({ kind: "user", text, timestamp: ts });
const assistant = (text: string): ChatMessage => ({ kind: "assistant", text, timestamp: ts });
const end = (successful = true): ChatMessage => ({ kind: "session_end", successful, durationMs: 900, costUsd: 0, numTurns: 1, timestamp: ts });
const permission: ChatMessage = { kind: "permission_request", requestId: "req-1", toolName: "Bash", message: "Run tests", timestamp: ts };
const base = (extra: Partial<ChatSession> = {}): ChatSession => ({
  id: "s1", label: "Chat", messages: [user("Add the export")], status: "open", harness: "claude",
  backendSessionId: "b1", providerResumeId: null, lifecycle: "idle", projectPath: "/project", ...extra,
});
const put = (extra: Partial<ChatSession>) => {
  act(() => {
    useChatStore.setState((s) => ({ sessions: { ...s.sessions, s1: { ...(new Map(Object.entries(s.sessions)).get("s1") ?? base()), ...extra } } }));
  });
};
const mount = (initial: Partial<ChatSession> = {}) => {
  put({ ...base(), ...initial });
  return renderHook(() => { useChatAttentionDriver("s1"); return useChatAttention("s1"); });
};
const liveTurn = (messages: ChatMessage[], extra: Partial<ChatSession> = {}) => {
  put({ lifecycle: "streaming" });
  put({ messages, lifecycle: "idle", ...extra });
};

beforeEach(() => {
  mockClassify.mockReset().mockResolvedValue({ status: "ok", data: "needs_you" });
  useUIStore.setState({ connection: { ...useUIStore.getState().connection, decisions: {}, viewed: {} } });
});
afterEach(() => { useChatStore.setState({ sessions: {} }); });

describe("useChatAttentionDriver", () => {
  it("classifies a live turn once and skips pending permissions, failed turns, and queued replies", async () => {
    const { result, rerender } = mount();
    liveTurn([user("Run"), permission]);
    await waitFor(() => { expect(result.current.state).toBe("blocked"); });
    liveTurn([user("Run"), assistant("Starting"), end(false)]);
    liveTurn([user("Run"), assistant("Done?"), end()], { queuedMessages: ["next"] });
    expect(mockClassify).not.toHaveBeenCalled();

    liveTurn([user("Add it"), assistant("Want me to create it?"), end()], { queuedMessages: [] });
    await waitFor(() => { expect(result.current.state).toBe("needs-you"); });
    expect(mockClassify).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ project_path: "/project", session_id: "s1", message: "Want me to create it?", allow_inference: true }));
    rerender();
    put({ updatedAt: "later" });
    expect(mockClassify).toHaveBeenCalledTimes(1);
  });

  it("uses lookup-only for replayed history, falls back on error, and skips discussions/children/viewed turns", async () => {
    mockClassify.mockResolvedValue({ status: "ok", data: "undecided" });
    const replay = mount({ messages: [user("Add it"), assistant("Want me to create it?"), end()] });
    await waitFor(() => { expect(mockClassify).toHaveBeenCalledWith(expect.objectContaining({ allow_inference: false })); });
    await waitFor(() => {
      const decisions = new Map(Object.entries(useUIStore.getState().connection.decisions)).get("s1");
      expect(Object.values(decisions ?? {})).toEqual(["undecided"]);
    });
    expect(replay.result.current.state).toBe("idle");
    replay.unmount();

    mockClassify.mockRejectedValue(new Error("offline"));
    const live = mount();
    liveTurn([user("Add it"), assistant("Done."), end()]);
    await waitFor(() => { expect(live.result.current.state).toBe("your-turn"); });

    const done = [user("a"), assistant("b"), end()];
    expect(planTurnAttention(base({ messages: done, discussion: {} as never }), {}, null, true).kind).toBe("skip");
    expect(planTurnAttention(base({ messages: done, providerChild: {} as never }), {}, null, true).kind).toBe("skip");
    const plan = planTurnAttention(base({ messages: done }), {}, null, false);
    expect(plan.kind).toBe("lookup");
    if (plan.kind === "skip") throw new Error("expected a turn");
    expect(planTurnAttention(base({ messages: done }), {}, plan.turn.key, false).kind).toBe("skip");
  });
});
