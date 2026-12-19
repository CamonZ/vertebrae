import { required } from "../../test/required";
import { act, cleanup, render } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { ChatMessages } from "./ChatMessages";
import { useChatStore, type ChatMessage } from "../../stores/chatStore";
import { materializeLiveAssistantMessages } from "../../chat/liveAssistantMessages";

const counts = vi.hoisted(() => ({ conversions: 0, rows: 0, threads: 0 }));

vi.mock("./chatMessagesToThread", async (importOriginal) => {
  const original = await importOriginal<typeof import("./chatMessagesToThread")>();
  return {
    ...original,
    chatMessagesToThread: (...args: Parameters<typeof original.chatMessagesToThread>) => {
      counts.conversions++; counts.rows += args[0].length;
      return original.chatMessagesToThread(...args);
    },
  };
});
vi.mock("../thread", async (importOriginal) => {
  const original = await importOriginal<typeof import("../thread")>();
  return { ...original, Thread: (props: Parameters<typeof original.Thread>[0]) => { counts.threads++; return <original.Thread {...props} />; } };
});

const timestamp = "2026-11-03T12:00:00Z";
const delta = (itemId: string, text: string, turnId = "turn"): Extract<ChatMessage, { kind: "assistant" }> =>
  ({ kind: "assistant", itemId, turnId, text, timestamp, lifecycle: "streaming", isPartial: true });

function Surface({ id }: { id: string }) {
  const messages = useChatStore((s) => required(s.sessions[id]).messages);
  return <ChatMessages sessionId={id} messages={messages} assistantLabel="Agent" isEmpty={false} isActive isWaiting={false} streamingAssistant={null} />;
}

afterEach(() => { cleanup(); useChatStore.getState().reset(); });

it.each([0, 500])("isolates 60 live deltas from %i completed rows and seals on completion/interrupt", (historySize) => {
  const store = useChatStore.getState();
  const id = store.openSession("Isolation");
  const history: ChatMessage[] = Array.from({ length: historySize }, (_, i) => ({ kind: "assistant", itemId: `h-${String(i)}`, text: `Completed ${String(i)}`, timestamp, lifecycle: "completed" }));
  useChatStore.setState((s) => ({ sessions: { ...s.sessions, [id]: { ...s.sessions[id], messages: history } } }));

  store.addMessage(id, delta("a", "first"));
  store.addMessage(id, { kind: "tool_call", toolId: "tool", toolName: "Bash", input: '{"command":"true"}', timestamp });
  store.addMessage(id, delta("b", "second"));

  const root = render(<Surface id={id} />);
  const slots = required(useChatStore.getState().sessions[id]).messages;
  const before = { ...counts };
  for (let i = 0; i < 60; i++) act(() => { store.addMessage(id, delta(i % 2 ? "b" : "a", " chunk")); });

  expect(required(useChatStore.getState().sessions[id]).messages).toBe(slots);
  expect(counts).toEqual(before);
  expect(required(root.container.querySelectorAll(".evprose--plain")[0]).textContent).toBe("first" + " chunk".repeat(30));
  expect(required(root.container.querySelectorAll(".evprose--plain")[1]).textContent).toBe("second" + " chunk".repeat(30));

  act(() => { store.completeAssistantMessage(id, "turn", "a", "authoritative"); });
  act(() => { store.interruptStreamingAssistant(id, "turn", "b"); });
  const final = required(useChatStore.getState().sessions[id]);
  expect(final.messages.slice(-3)).toEqual([
    expect.objectContaining({ itemId: "a", text: "authoritative", lifecycle: "completed" }),
    expect.objectContaining({ toolId: "tool" }),
    expect.objectContaining({ itemId: "b", text: "second" + " chunk".repeat(30), lifecycle: "interrupted" }),
  ]);

  act(() => { store.addMessage(id, delta("a", "late")); });
  expect(materializeLiveAssistantMessages(required(useChatStore.getState().sessions[id])).messages).toEqual(final.messages);
});

it("handles tool boundaries, authoritative empty snapshots, reused item ids, and clearMessages", () => {
  const store = useChatStore.getState();
  const id = store.openSession("Boundaries");
  store.addMessage(id, delta("same", "x"));
  store.addMessage(id, delta("same", "x"));
  const root = render(<Surface id={id} />);
  act(() => { store.addMessage(id, { kind: "tool_call", toolName: "Bash", toolId: "tool", input: "{}", timestamp }); });
  const slots = required(useChatStore.getState().sessions[id]).messages;
  const before = { ...counts };
  act(() => { store.addMessage(id, delta("same", "x")); });
  expect(counts).toEqual(before);
  expect(required(useChatStore.getState().sessions[id]).messages).toBe(slots);
  expect(root.container.querySelector(".evprose--plain")?.textContent).toBe("xxx");

  act(() => { store.completeAssistantMessage(id, "turn", "same", ""); });
  expect(required(useChatStore.getState().sessions[id]).messages[0]).toMatchObject({ text: "", lifecycle: "completed" });
  act(() => {
    store.addMessage(id, { ...delta("done", "Completed original"), lifecycle: "completed", isPartial: false });
    store.addMessage(id, { kind: "user", text: "Next", timestamp });
    store.addMessage(id, delta("done", "New live", "next"));
    store.addMessage(id, delta("done", " continued", "next"));
  });
  expect([...root.container.querySelectorAll(".markdown-content")].map((n) => n.textContent)).toContain("Completed original");
  expect(root.container.querySelector(".evprose--plain")?.textContent).toBe("New live continued");

  act(() => { store.interruptStreamingAssistant(id, "next"); });
  expect(required(useChatStore.getState().sessions[id]).messages.at(-1)).toMatchObject({ text: "New live continued", lifecycle: "interrupted" });
  act(() => { store.clearMessages(id); });
  expect(required(useChatStore.getState().sessions[id]).liveAssistantMessages).toBeUndefined();
});
