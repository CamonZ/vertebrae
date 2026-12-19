import { describe, it, expect } from "vitest";
import {
  runToThreads,
  runToRun,
  msgsToThread,
  conversationEventsToThread,
  stepKindFromStepType,
  humanDuration,
  type RunInput,
  type ChatMsg,
} from "./normalize";
import type { LlmInferenceConfig, SessionLog, StepConfig, StepExecution, TaskRun } from "../../bindings";
import { parseSessionLogs, type ConversationEvent } from "../../types/conversation";

const RUN_ID = "run-1";
const T0 = "2024-01-01T10:00:00Z";

function taskRun(startedAt = T0): TaskRun {
  return {
    id: RUN_ID, task_id: "task-1", project_id: "proj-1", user_id: null, status: "executing",
    max_concurrency: null, started_at: startedAt, ended_at: null, stop_requested_at: null,
    latest_step_execution_id: null, outcome_kind: null, outcome_context: null,
    parent_task_run_id: null, root_task_run_id: null, triggered_by_step_execution_id: null,
    inserted_at: null, updated_at: null,
  };
}

function llmConfig(prompt: string): StepConfig {
  return { version: 1, prompt, output_schema: null, agents: [], skills: [], agent_config: {} as LlmInferenceConfig["agent_config"] };
}

function exec(over: Partial<StepExecution> & { id: string }): StepExecution {
  return {
    task_id: "task-1", task_run_id: RUN_ID, workflow_id: "wf-1", step_name: "step",
    step_type: "llm_inference", started_at: T0, completed_at: null, status: "completed",
    config: null, output: null, context: null, transition_result: null, model_used: null,
    model_provider: null, token_usage: null, cost_usd: null, duration_ms: null,
    handoff: null, session_id: null, ...over,
  };
}

function hlog(
  execId: string,
  type: string,
  data: Record<string, unknown>,
  createdAt: string,
  opts: { streamId?: string; turnId?: string; itemId?: string; parentToolCallId?: string } = {}
): SessionLog {
  const streamId = opts.streamId ?? "root";
  const eventId = opts.itemId ?? `${execId}-${createdAt}-${type}`;
  return {
    id: eventId,
    step_execution_id: execId,
    format: "harness",
    content: JSON.stringify({
      version: 1, event_id: eventId, stream_id: streamId,
      correlation: {
        session_id: "session-1", thread_id: `${streamId}-thread`,
        ...(opts.turnId ? { turn_id: opts.turnId } : {}),
        ...(opts.itemId ? { item_id: opts.itemId } : {}),
        ...(opts.parentToolCallId ? { parent_tool_call_id: opts.parentToolCallId } : {}),
      },
      timestamp: createdAt, semantics: "snapshot", type, data,
    }),
    created_at: createdAt,
  };
}

function runInput(stepExecutions: StepExecution[], logsByExecutionId: Record<string, SessionLog[]> = {}): RunInput {
  return { taskRun: taskRun(), stepExecutions, logsByExecutionId };
}

function must<T>(val: T | undefined, label = "value"): T {
  if (val === undefined) throw new Error(`expected ${label}`);
  return val;
}

describe("stepKindFromStepType & humanDuration", () => {
  it.each([
    ["llm", "llm"], ["llm_inference", "llm"], ["structured_inference", "structured"],
    ["execute", "execute"], ["route", "route"], ["human_input", "human"],
    ["wait_children", "wait"], ["stop", "stop"], ["finish", "finish"], [null, "llm"],
  ] as const)("maps %s -> %s", (input, expected) => {
    expect(stepKindFromStepType(input)).toBe(expected);
  });

  it.each([
    [142, "142ms"], [9000, "9.0s"], [8 * 60_000 + 58_000, "8m 58s"], [7 * 3_600_000 + 36 * 60_000, "7h 36m"],
  ])("formats %d ms -> %s", (d, expected) => {
    expect(humanDuration(d)).toBe(expected);
  });
});

describe("runToThreads & runToRun", () => {
  it("orders executions by started_at, derives step head/runtime, and wraps in runToRun", () => {
    const input = runInput([
      exec({ id: "e2", step_name: "second", started_at: "2024-01-01T10:05:00Z" }),
      exec({ id: "e1", step_name: "first", started_at: T0, duration_ms: 9000 }),
    ]);
    const run = runToRun(input);
    expect(run.id).toBe(RUN_ID);
    expect(run.threads.map((t) => t.id)).toEqual(["e1", "e2"]);
    expect(run.threads[0]?.step).toMatchObject({ to: "first", kind: "llm", rel: "+0ms", runtime: "9.0s" });
    expect(run.threads[1]?.step?.rel).toBe("+5m 0s");
  });

  it("renders finish and wait_children steps as terminal cards without parsing logs", () => {
    const threads = runToThreads(
      runInput(
        [
          exec({ id: "f1", step_name: "Complete", step_type: "finish", started_at: T0 }),
          exec({ id: "w1", step_name: "wait_for_children", step_type: "wait_children", started_at: "2024-01-01T10:01:00Z", output: "Waiting on 3 child tasks" }),
        ],
        { f1: [{ ...hlog("f1", "text", {}, "bad"), content: "not json" }] }
      )
    );
    const finish = threads.at(0);
    const wait = threads.at(1);
    expect(finish?.kind).toBe("finish");
    expect(finish?.turns.at(0)?.messages).toEqual([expect.objectContaining({ type: "result", label: "finish", body: "Task completed by finish step" })]);
    expect(wait?.step?.kind).toBe("wait");
    expect(wait?.turns.at(0)?.messages).toEqual([expect.objectContaining({ type: "wait", text: "Waiting on 3 child tasks", childRunIds: [] })]);
  });

  it("renders structured_inference with State input, output, and meta (never prompt)", () => {
    const [t] = runToThreads(
      runInput([
        exec({
          id: "si-1", step_type: "structured_inference",
          config: { version: 1, provider: "typesafe", model: "jev", state: { title: "Resolved title" }, questions: { type: "object" } },
          output: '{"ok":true}',
          context: JSON.stringify({ structured_inference: { provider: "typesafe", meta: { latency_ms: 12 } } }),
        }),
      ])
    );
    const msgs = must(t).turns.flatMap((turn) => turn.messages);
    expect(must(t).kind).toBe("structured");
    expect(msgs[0]).toMatchObject({ type: "system", label: "State" });
    const results = msgs.filter((m) => m.type === "result");
    expect(results.map((r) => r.label)).toEqual(["output", "meta"]);
    expect(results[0]?.body).toBe('{"ok":true}');
    expect(JSON.parse(must(results[1]).body)).toEqual({ latency_ms: 12 });
  });

  it("preserves execute step logs verbatim even when they match output", () => {
    const text = "**output**";
    const [t] = runToThreads(
      runInput(
        [exec({ id: "ex1", step_type: "execute", output: text })],
        { ex1: ["first", "second"].map((itemId) => hlog("ex1", "text", { text }, "2024-01-01T10:00:01Z", { itemId })) }
      )
    );
    expect(must(t).kind).toBe("execute");
    expect(must(t).turns.flatMap((turn) => turn.messages)).toMatchObject([
      { type: "agent", itemId: "first", prose: text, proseFormat: "plain" },
      { type: "agent", itemId: "second", prose: text, proseFormat: "plain" },
      { type: "result", body: text },
    ]);
  });

  it("normalizes harness prompt, reasoning, assistant text, tools, file_change, and plan", () => {
    const [t] = runToThreads(
      runInput(
        [exec({ id: "e1", config: llmConfig("do the thing"), model_used: "claude-sonnet-4.5" })],
        {
          e1: [
            hlog("e1", "session_started", { provider: "anthropic", model: "claude-sonnet-4.5" }, "2024-01-01T10:00:01Z"),
            hlog("e1", "reasoning", { text: "Planning." }, "2024-01-01T10:00:02Z", { turnId: "t1" }),
            hlog("e1", "text", { text: "Running tests." }, "2024-01-01T10:00:03Z", { turnId: "t1" }),
            hlog("e1", "tool_call", { tool_call_id: "tu-1", name: "Bash", input: { command: "mix test" } }, "2024-01-01T10:00:04Z", { turnId: "t1" }),
            hlog("e1", "tool_output", { tool_call_id: "tu-1", output: "2 failed", status: "failed" }, "2024-01-01T10:00:05Z", { turnId: "t1" }),
            hlog("e1", "file_change", { tool_call_id: "p1", status: "completed", changes: [{ path: "lib/x.ex", kind: "update", patch: "@@ -1 +1 @@" }] }, "2024-01-01T10:00:06Z", { turnId: "t1" }),
            hlog("e1", "file_change", { tool_call_id: "p2", status: "completed", changes: [{ path: "new.ts", kind: "add", patch: "hello\nworld" }] }, "2024-01-01T10:00:07Z", { turnId: "t1" }),
            hlog("e1", "plan", { entries: [{ id: "1", text: "write test", status: "completed" }, { id: "2", text: "pass", status: "pending" }] }, "2024-01-01T10:00:08Z", { turnId: "t1" }),
          ],
        }
      )
    );
    const msgs = must(t).turns[0]?.messages ?? [];
    expect(msgs[0]).toMatchObject({ type: "system", label: "System", text: "do the thing", body: "do the thing" });
    const agents = msgs.filter((m) => m.type === "agent");
    expect(agents).toMatchObject([
      { speaker: "Agent · claude-sonnet-4.5 · reasoning", prose: "Planning." },
      { speaker: "Agent · claude-sonnet-4.5", prose: "Running tests." },
    ]);
    const tools = msgs.filter((m) => m.type === "tool");
    expect(tools[0]).toMatchObject({ toolId: "tu-1", kind: "shell", cmd: "mix test", status: "err", error: true, body: "2 failed" });
    expect(tools[1]).toMatchObject({ cmd: "apply_patch", em: "lib/x.ex", payloadDiffs: [{ path: "lib/x.ex", diff: "@@ -1 +1 @@" }] });
    expect(tools[2]?.payloadDiffs).toBeUndefined();
    expect(tools[2]?.body).toContain("hello");
    expect(tools[3]).toMatchObject({ name: "todo_list", summary: "1/2", body: "[x] write test\n[ ] pass" });
  });

  it("appends output/handoff result and dedups matching trailing assistant text", () => {
    const finalText = "All set.";
    const [deduped, handoff] = runToThreads(
      runInput(
        [
          exec({ id: "ed", started_at: T0, output: finalText }),
          exec({ id: "eh", started_at: "2024-01-01T10:01:00Z", handoff: '{"workspace":"/tmp"}' }),
        ],
        {
          ed: [
            hlog("ed", "text", { text: finalText }, "2024-01-01T10:00:01Z", { turnId: "t1" }),
            hlog("ed", "turn_finished", { status: "completed", result_text: finalText }, "2024-01-01T10:00:02Z", { turnId: "t1" }),
          ],
        }
      )
    );
    const dMsgs = must(deduped).turns.flatMap((t) => t.messages);
    expect(dMsgs.filter((m) => m.type === "result")).toEqual([expect.objectContaining({ label: "output", body: finalText })]);
    expect(dMsgs.some((m) => m.type === "agent")).toBe(false);
    expect(must(handoff).turns.flatMap((t) => t.messages)).toContainEqual(
      expect.objectContaining({ type: "result", label: "handoff", body: '{"workspace":"/tmp"}' })
    );
  });

  it("nests child events using parent tool-call correlation", () => {
    const [t] = runToThreads(
      runInput([exec({ id: "e1" })], {
        e1: [
          hlog("e1", "tool_call", { tool_call_id: "task-1", name: "Task", input: { description: "explore" } }, "2024-01-01T10:00:01Z", { turnId: "rt" }),
          hlog("e1", "text", { text: "Child working." }, "2024-01-01T10:00:02Z", { streamId: "child", turnId: "ct", parentToolCallId: "task-1" }),
          hlog("e1", "tool_call", { tool_call_id: "cb", name: "Bash", input: { command: "ls" } }, "2024-01-01T10:00:03Z", { streamId: "child", turnId: "ct", parentToolCallId: "task-1" }),
          hlog("e1", "tool_output", { tool_call_id: "cb", output: "a b c", status: "completed" }, "2024-01-01T10:00:04Z", { streamId: "child", turnId: "ct", parentToolCallId: "task-1" }),
          hlog("e1", "text", { text: "Subagent done." }, "2024-01-01T10:00:05Z", { turnId: "rt" }),
        ],
      })
    );
    const msgs = must(t).turns[0]?.messages ?? [];
    const spawn = msgs.find((m) => m.type === "spawn");
    expect(spawn).toBeDefined();
    expect(msgs.some((m) => m.type === "tool" && m.toolId === "task-1")).toBe(false);
    expect(spawn?.thread.turns[0]?.messages).toMatchObject([
      { type: "agent", prose: "Child working." },
      { type: "tool", toolId: "cb", body: "a b c" },
    ]);
    expect(msgs.filter((m) => m.type === "agent" && m.prose === "Subagent done.")).toHaveLength(1);
  });
});

describe("msgsToThread", () => {
  it("opens turns per user message, nests tools, and wires onToggle", () => {
    const calls: [string | number, number][] = [];
    const msgs: ChatMsg[] = [
      { id: 1, role: "user", text: "hi" },
      { id: 2, role: "assistant", speaker: "sacrum", model: "orchestrator", prose: "hello", tools: [{ evt: "x", type: "tool", name: "query_runs" }] },
    ];
    const t = msgsToThread(msgs, (id, ti) => { calls.push([id, ti]); });
    expect(t.id).toBe("chat-thread");
    const turnMsgs = t.turns.at(0)?.messages ?? [];
    expect(turnMsgs.at(0)).toMatchObject({ type: "user", text: "hi" });
    const agent = turnMsgs.at(1);
    expect(agent).toMatchObject({ type: "agent", prose: "hello" });
    if (agent?.type === "agent") agent.tools?.at(0)?.onToggle?.();
    expect(calls).toEqual([[2, 0]]);
  });
});

describe("conversationEventsToThread", () => {
  it("pairs reused call ids with results from their own stream", () => {
    const call = { tool_call_id: "read", name: "Read", input: {} };
    const thread = conversationEventsToThread(
      parseSessionLogs([
        hlog("e2", "tool_call", call, "2024-01-01T10:00:01Z"),
        hlog("e2", "tool_call", call, "2024-01-01T10:00:02Z", { streamId: "other" }),
        hlog("e2", "tool_output", { tool_call_id: "read", output: "other", status: "failed" }, "2024-01-01T10:00:03Z", { streamId: "other" }),
        hlog("e2", "tool_output", { tool_call_id: "read", output: "root", status: "completed" }, "2024-01-01T10:00:04Z"),
      ])
    );
    const msgs = thread.turns.flatMap((turn) => turn.messages);
    expect(msgs).toMatchObject([
      { toolId: "read", status: "done", recordedResult: "root" },
      { toolId: "read", status: "err", recordedResult: "other" },
    ]);
    expect(new Set(msgs.map((m) => m.evt)).size).toBe(2);
  });

  it("formats background work detail only when distinct from description", () => {
    const bg = (progress: string | null, error: string | null = null) =>
      conversationEventsToThread([{
        kind: "background_work", timestamp: "2026-08-02T00:00:03Z",
        update: {
          eventId: "bg-1", workId: "work-1", generation: 1, kind: "command", providerKind: null,
          status: error ? "failed" : "completed", description: "Wait for page load", progress,
          launchToolId: null, startedAt: null, finishedAt: null, error,
          observedAt: "2026-08-02T00:00:03Z", turnId: null, threadId: null,
        },
      }]).turns[0]?.messages[0];
    expect(bg("Wait for page load")).toMatchObject({ label: "Background command", text: "Wait for page load · completed" });
    expect(bg("loaded 3 pages")).toMatchObject({ text: "Wait for page load · completed · loaded 3 pages" });
    expect(bg(null, "exit 1")).toMatchObject({ text: "Wait for page load · failed · exit 1" });
  });

  it("preserves assistant itemId and retains subagent user input inside spawned thread", () => {
    const events: ConversationEvent[] = [
      { kind: "user_message", timestamp: "2026-08-02T00:00:00Z", text: "Main request" },
      { kind: "tool_call", timestamp: "2026-08-02T00:00:01Z", toolId: "spawn-1", toolName: "Agent", displayName: "delegate", icon: "git-branch", summary: "delegate", input: { collab_tool: "spawnAgent", prompt: "Investigate" } },
      { kind: "user_message", timestamp: "2026-08-02T00:00:02Z", text: "Child instructions", parentToolUseId: "spawn-1" },
      { kind: "assistant_message", timestamp: "2026-08-02T00:00:03Z", text: "Child result", itemId: "item-42", parentToolUseId: "spawn-1" },
    ];
    const thread = conversationEventsToThread(events);
    expect(thread.turns).toHaveLength(1);
    const spawn = thread.turns[0]?.messages.find((m) => m.type === "spawn");
    expect(spawn?.thread.turns[0]?.messages).toMatchObject([
      { type: "user", text: "Child instructions" },
      { type: "agent", prose: "Child result", itemId: "item-42" },
    ]);
  });
});
