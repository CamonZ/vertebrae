import { required } from "../../test/required";
import { describe, it, expect, vi } from "vitest";
import { chatMessagesToThread, LOCAL_CHAT_THREAD_ID } from "./chatMessagesToThread";
import type { ChatMessage } from "../../stores/chatStore";
import type { AgentMessage, ErrorMessage, Message, ToolMessage, UserMessage } from "../thread/types";

const TS = "2024-01-01T12:00:00Z";

function build(
  messages: ChatMessage[],
  opts?: {
    collapsed?: Set<string>;
    onToggleTool?: (toolId: string) => void;
    assistantLabel?: string;
    gate?: Parameters<typeof chatMessagesToThread>[1]["gate"];
  }
) {
  return chatMessagesToThread(messages, {
    collapsed: opts?.collapsed ?? new Set<string>(),
    onToggleTool: opts?.onToggleTool,
    assistantLabel: opts?.assistantLabel,
    gate: opts?.gate,
  });
}

function firstTool(messages: Message[]): ToolMessage {
  const t = messages.find((m) => m.type === "tool");
  if (!t) throw new Error("no tool message in turn");
  return t;
}

describe("chatMessagesToThread", () => {
  it("uses stable thread id and groups turns by user messages with provider speaker", () => {
    expect(build([])).toMatchObject({ id: LOCAL_CHAT_THREAD_ID, turns: [] });

    const thread = build(
      [
        { kind: "user", text: "first", timestamp: TS },
        { kind: "assistant", text: "reply 1", timestamp: TS, isPartial: false },
        { kind: "user", text: "second", timestamp: TS },
        { kind: "assistant", text: "streaming...", timestamp: TS, isPartial: true },
      ],
      { assistantLabel: "Codex" }
    );
    expect(thread.turns).toHaveLength(2);
    const user0 = required(thread.turns[0]).messages[0] as UserMessage;
    const agent0 = required(thread.turns[0]).messages[1] as AgentMessage;
    const agent1 = required(thread.turns[1]).messages[1] as AgentMessage;
    expect(user0).toMatchObject({ type: "user", role: "human", label: "You", text: "first" });
    expect(agent0).toMatchObject({ type: "agent", speaker: "Codex", prose: "reply 1" });
    expect(agent0.streaming ?? false).toBe(false);
    expect(agent1.streaming).toBe(true);
  });

  it("preserves item identity and renders interrupted text as plain non-streaming prose", () => {
    const thread = build([
      { kind: "assistant", itemId: "item-1", text: "*literal*", timestamp: TS, isPartial: false, lifecycle: "interrupted" },
      { kind: "assistant", itemId: "item-2", text: "**rich**", timestamp: TS, isPartial: false, lifecycle: "completed" },
    ]);
    const agents = required(thread.turns[0]).messages.filter((m): m is AgentMessage => m.type === "agent");
    expect(agents[0]).toMatchObject({ itemId: "item-1", lifecycle: "interrupted", proseFormat: "plain", streaming: false });
    expect(agents[1]).toMatchObject({ itemId: "item-2", lifecycle: "completed", prose: "**rich**" });
    expect(required(agents[1]).proseFormat).toBeUndefined();
  });

  it("merges tool_call and tool_result across turns, handles error/collapsed states, and updates ACP summaries", () => {
    const onToggle = vi.fn();
    const thread = build(
      [
        { kind: "user", text: "run", timestamp: TS },
        { kind: "tool_call", toolName: "read_file", toolId: "t1", input: '{"path":"/x.ts"}', summary: "Reading", timestamp: TS },
        { kind: "tool_call", toolName: "read_file", toolId: "t1", input: '{"path":"/x.ts"}', summary: "Read config", timestamp: TS },
        { kind: "tool_call", toolName: "Read", toolId: "t2", input: "{}", timestamp: TS },
        { kind: "user", text: "still there?", timestamp: TS },
        { kind: "tool_result", toolId: "t1", result: "file body", isError: false, timestamp: TS },
        { kind: "tool_result", toolId: "t2", result: "boom", isError: true, timestamp: TS },
      ],
      { collapsed: new Set(["t1"]), onToggleTool: onToggle }
    );

    const tools = required(thread.turns[0]).messages.filter((m): m is ToolMessage => m.type === "tool");
    expect(tools).toHaveLength(2);
    expect(tools[0]).toMatchObject({ evt: "t1", em: "Read config", body: "file body", status: "done", collapsed: true });
    expect(tools[1]).toMatchObject({ evt: "t2", body: "boom", status: "err", error: true, collapsed: false });
    tools[0]?.onToggle?.();
    expect(onToggle).toHaveBeenCalledWith("t1");
    expect(required(thread.turns[1]).messages.filter((m) => m.type !== "user")).toEqual([]);
  });

  it.each([
    {
      name: "Bash with description",
      input: '{"command":"pwd","description":"Print working directory"}',
      expected: { cmd: "pwd", reportedSummary: "Print working directory" },
    },
    {
      name: "unparseable Bash input falls back to raw",
      input: "not json",
      expected: { cmd: "not json" },
    },
  ])("maps Bash tool calls: $name", ({ input, expected }) => {
    const thread = build([{ kind: "tool_call", toolName: "Bash", toolId: "b1", input, timestamp: TS }]);
    expect(firstTool(required(thread.turns[0]).messages)).toMatchObject(expected);
  });

  it("renders a structured file_edit once and hides its generic tool lifecycle", () => {
    const thread = build([
      { kind: "user", text: "edit it", timestamp: TS },
      { kind: "tool_call", toolName: "Edit", toolId: "file-1", input: '{"file_path":"/repo/src/lib.ts"}', timestamp: TS },
      { kind: "tool_result", toolId: "file-1", result: "ok", isError: false, timestamp: TS },
      {
        kind: "file_edit", toolId: "file-1", status: "completed", timestamp: TS,
        changes: [{ path: "src/lib.ts", kind: "update", diff: "@@\n-old\n+new" }],
      },
    ]);
    const tools = required(thread.turns[0]).messages.filter((m): m is ToolMessage => m.type === "tool");
    expect(tools).toHaveLength(1);
    expect(tools[0]).toMatchObject({ evt: "file-1", cmd: "apply_patch", status: "done" });
    expect(tools[0]?.body).toContain("+new");
  });

  it("keeps child-agent events out of the parent chat transcript", () => {
    const thread = build([
      { kind: "user", text: "spawn", timestamp: TS },
      { kind: "tool_call", toolName: "Agent", toolId: "spawn-1", input: '{"description":"helper"}', timestamp: TS },
      { kind: "assistant", text: "child findings", timestamp: TS, parentToolUseId: "spawn-1" },
      { kind: "assistant", text: "main answer", timestamp: TS },
    ]);
    const msgs = required(thread.turns[0]).messages;
    expect(msgs.some((m) => m.type === "spawn")).toBe(false);
    expect(msgs.some((m) => m.type === "tool" && m.evt === "spawn-1")).toBe(true);
    expect(msgs.some((m) => m.type === "agent" && m.prose === "child findings")).toBe(false);
    expect(msgs.find((m): m is AgentMessage => m.type === "agent")?.prose).toBe("main answer");
  });

  it("drops session lifecycle and permission_request events, and maps error/warning/task_notification", () => {
    expect(
      build([
        { kind: "session_start", model: "claude-sonnet-4.5", timestamp: TS },
        { kind: "permission_request", requestId: "r1", toolName: "Bash", message: "approve?", input: "{}", timestamp: TS },
        { kind: "session_end", durationMs: 1, costUsd: 0, numTurns: 1, timestamp: TS },
      ]).turns
    ).toEqual([]);

    const errThread = build([{ kind: "error", message: "Connection failed", timestamp: TS }]);
    expect(required(errThread.turns[0]).messages[0] as ErrorMessage).toMatchObject({ type: "error", title: "Connection failed" });

    const warnThread = build([{ kind: "warning", message: "Reconnecting... 1/5", timestamp: TS }]);
    expect(required(warnThread.turns[0]).messages[0] as ErrorMessage).toMatchObject({ title: "Reconnecting... 1/5", severity: "warning" });

    const notifThread = build([
      { kind: "assistant", text: "partial", timestamp: TS, isPartial: true },
      { kind: "task_notification", message: "bg done", timestamp: TS },
    ]);
    const msgs = required(notifThread.turns[0]).messages;
    expect(msgs.some((m) => m.type === "user")).toBe(false);
    expect((msgs.find((m) => m.type === "agent") as AgentMessage).streaming).toBe(true);
  });

  it("renders gate evaluations and gate submissions as dedicated cards", () => {
    const gate = { task_run_id: "run-1", step_name: "approve", execution_id: "exec-2", artifact: "approval" };
    const evalThread = build(
      [{ kind: "gate_evaluation", attempt: 2, verdict: { reasons: "Missing rollback" }, timestamp: TS }],
      { gate }
    );
    expect(required(evalThread.turns[0]).messages[0]).toMatchObject({
      type: "gate_evaluation",
      attempt: 2,
      verdict: { reasons: "Missing rollback" },
    });

    const subThread = build(
      [
        {
          kind: "tool_call", toolName: "Bash", toolId: "sub-1", timestamp: TS,
          input: JSON.stringify({
            command: `vtb artifact add approval.json --subject-type step_execution --subject-id exec-2 --logical-name approval --body '{"approved":true}'`,
          }),
        },
        { kind: "tool_result", toolId: "sub-1", result: "added", isError: false, timestamp: TS },
      ],
      { gate }
    );
    expect(required(subThread.turns[0]).messages[0]).toMatchObject({ type: "resolution_submission" });
  });
});
