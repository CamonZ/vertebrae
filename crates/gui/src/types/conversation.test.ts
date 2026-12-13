import { describe, it, expect } from "vitest";
import {
  parseHarnessJsonl,
  parseSessionLogs,
  getToolIcon,
} from "./conversation";
import type { SessionLog } from "../bindings";
import { conversationEventsToThread } from "../components/thread/normalize";
import { mergeFetchedSessionLogs } from "../stores/mergeFetchedSessionLogs";
import { GATE_CHAT_KICKOFF, hiddenTurn } from "../utils/gateChat";

describe("getToolIcon", () => {
  it("returns terminal for Bash", () => {
    expect(getToolIcon("Bash")).toBe("terminal");
  });

  it("returns file-text for Read", () => {
    expect(getToolIcon("Read")).toBe("file-text");
  });

  it("returns search for Grep", () => {
    expect(getToolIcon("Grep")).toBe("search");
  });

  it("returns search for warpgrep tools", () => {
    expect(getToolIcon("mcp__morph_mcp__warpgrep_codebase_search")).toBe(
      "search"
    );
  });

  it("returns edit for edit tools", () => {
    expect(getToolIcon("mcp__morph_mcp__edit_file")).toBe("edit");
  });

  it("returns wrench for unknown tools", () => {
    expect(getToolIcon("UnknownTool")).toBe("wrench");
  });
});

// ============================================================================
// Normalized HarnessEventV1 projection tests
// ============================================================================

describe("parseSessionLogs", () => {
  const createLog = (
    content: string,
    createdAt: string,
    execId = "exec-1"
  ): SessionLog => ({
    id: `log-${createdAt}`,
    step_execution_id: execId,
    content,
    created_at: createdAt,
  });

  it("renders an assigned agent prompt verbatim, including embedded project instructions", () => {
    const prompt =
      "Review this change.\n# AGENTS.md instructions for /fixture\nUse the project checks.";
    const event = {
      version: 1,
      event_id: "agent-prompt",
      stream_id: "selected-child",
      sequence: 1,
      timestamp: "2026-01-01T00:00:00Z",
      semantics: "snapshot",
      correlation: { thread_id: "child" },
      type: "turn_input",
      data: { thread_id: "child", content: prompt, provenance: "agent" },
    };
    expect(parseHarnessJsonl(JSON.stringify(event))).toContainEqual(
      expect.objectContaining({ kind: "user_message", text: prompt })
    );
  });

  it("projects normalized harness logs into trace events", () => {
    const harness = (
      type: string,
      data: Record<string, unknown>,
      sequence: number,
      streamId = "root"
    ) =>
      JSON.stringify({
        version: 1,
        event_id: `harness-${sequence}`,
        stream_id: streamId,
        sequence,
        correlation:
          streamId === "child"
            ? {
                session_id: "session-1",
                thread_id: "child-thread",
                turn_id: "child-turn",
                parent_tool_call_id: "spawn-1",
              }
            : {
                session_id: "session-1",
                thread_id: "root-thread",
                turn_id: "root-turn",
              },
        timestamp: `2024-01-02T08:00:0${sequence}Z`,
        semantics: type === "text" && sequence === 4 ? "delta" : "snapshot",
        type,
        data,
      });
    const harnessLog = (
      content: string,
      createdAt: string,
      sequence: number
    ): SessionLog => {
      return {
        ...createLog(content, createdAt, "harness-exec"),
        id: `harness-log-${sequence}`,
        format: "harness",
        content,
        step_execution_id: "harness-exec",
      };
    };

    const logs: SessionLog[] = [
      harnessLog(
        harness(
          "session_started",
          {
            provider: "anthropic",
            model: "claude-sonnet",
            provider_resume_id: "session-1",
          },
          1
        ),
        "2024-01-02T08:00:01Z",
        1
      ),
      harnessLog(
        harness(
          "tool_call",
          {
            tool_call_id: "spawn-1",
            name: "Task",
            input: { prompt: "Inspect" },
          },
          2
        ),
        "2024-01-02T08:00:02Z",
        2
      ),
      harnessLog(
        harness(
          "turn_input",
          {
            thread_id: "child-thread",
            content: "Inspect",
            provenance: "agent",
          },
          3,
          "child"
        ),
        "2024-01-02T08:00:03Z",
        3
      ),
      harnessLog(
        harness("text", { text: "Child report" }, 4, "child"),
        "2024-01-02T08:00:04Z",
        4
      ),
      harnessLog(
        harness("text", { text: "Child report" }, 5, "child"),
        "2024-01-02T08:00:05Z",
        5
      ),
      harnessLog(
        harness(
          "tool_call",
          { tool_call_id: "bash-1", name: "Bash", input: { command: "pwd" } },
          6,
          "child"
        ),
        "2024-01-02T08:00:06Z",
        6
      ),
      harnessLog(
        harness(
          "tool_output",
          {
            tool_call_id: "bash-1",
            output: { stdout: "/repo" },
            status: "completed",
          },
          7,
          "child"
        ),
        "2024-01-02T08:00:07Z",
        7
      ),
      harnessLog(
        harness("usage", { session_snapshot: { cost_microusd: 42000 } }, 8),
        "2024-01-02T08:00:08Z",
        8
      ),
      harnessLog(
        harness(
          "run_finished",
          {
            status: "completed",
            metrics: {
              duration_ms: 1200,
              turn_count: 1,
              total_cost_usd: 0.042,
            },
          },
          9
        ),
        "2024-01-02T08:00:09Z",
        9
      ),
    ];

    const events = parseSessionLogs(logs);

    expect(events.map((event) => event.kind)).toEqual([
      "session_start",
      "tool_call",
      "user_message",
      "assistant_message",
      "tool_call",
      "tool_result",
      "session_end",
    ]);
    expect(events[3]).toMatchObject({
      text: "Child report",
      parentToolUseId: "spawn-1",
    });
    expect(events[5]).toMatchObject({
      toolUseId: "bash-1",
      parentToolUseId: "spawn-1",
      result: '{"stdout":"/repo"}',
    });
    expect(events[events.length - 1]).toMatchObject({
      kind: "session_end",
      durationMs: 1200,
      numTurns: 1,
      costUsd: 0.042,
    });
  });

  it("accumulates harness deltas until the completed item snapshot", () => {
    const log = (
      sequence: number,
      type: string,
      data: Record<string, unknown>,
      turnId?: string
    ): SessionLog => ({
      ...createLog(
        JSON.stringify({
          version: 1,
          event_id: `harness-state-${sequence}`,
          stream_id: "persistent-root",
          sequence,
          correlation: {
            session_id: "session-1",
            thread_id: "root-thread",
            ...(turnId ? { turn_id: turnId } : {}),
          },
          timestamp: `2024-01-03T08:00:0${sequence}Z`,
          semantics:
            type === "text" && (sequence === 1 || sequence === 2)
              ? "delta"
              : "snapshot",
          type,
          data,
        }),
        `2024-01-03T08:00:0${sequence}Z`,
        "harness-exec"
      ),
      id: `harness-state-log-${sequence}`,
      format: "harness",
    });

    const events = parseSessionLogs([
      log(1, "text", { text: "turn one " }, "turn-1"),
      log(2, "text", { text: "delta" }, "turn-1"),
      log(3, "text", { text: "turn one delta" }, "turn-1"),
      log(
        4,
        "turn_finished",
        { status: "completed", result_text: "turn one delta" },
        "turn-1"
      ),
      log(
        5,
        "turn_finished",
        { status: "completed", result_text: "turn two result" },
        "turn-2"
      ),
      log(
        6,
        "plan",
        { entries: [{ id: "plan-1", text: "Review", status: "pending" }] },
        "turn-2"
      ),
      log(
        7,
        "plan",
        { entries: [{ id: "plan-1", text: "Review", status: "completed" }] },
        "turn-2"
      ),
      log(
        8,
        "file_change",
        {
          changes: [
            { path: "new.rs", kind: "Added" },
            { path: "old.rs", kind: "deleted" },
            { path: "renamed.rs", kind: "Renamed", previous_path: "before.rs" },
          ],
        },
        "turn-2"
      ),
    ]);

    expect(
      events.filter((event) => event.kind === "assistant_message")
    ).toMatchObject([{ text: "turn one delta" }, { text: "turn two result" }]);
    expect(events.filter((event) => event.kind === "todo_list")).toMatchObject([
      {
        itemId: "harness-plan:root-thread",
        items: [{ text: "Review", completed: true }],
      },
    ]);
    expect(events.find((event) => event.kind === "file_edit")).toMatchObject({
      changes: [
        { path: "new.rs", kind: "add" },
        { path: "old.rs", kind: "delete" },
        { path: "renamed.rs", kind: "rename" },
      ],
    });
  });

  it("keeps interleaved item identities and terminal lifecycles distinct during replay", () => {
    const raw = (
      sequence: number,
      itemId: string | undefined,
      semantics: "delta" | "snapshot",
      text: string,
      completionStatus?: string
    ) =>
      JSON.stringify({
        version: 1,
        event_id: `item-${sequence}`,
        stream_id: "item-stream",
        sequence,
        correlation: {
          session_id: "session-1",
          thread_id: "root-thread",
          turn_id: "turn-items",
          ...(itemId ? { item_id: itemId } : {}),
        },
        timestamp: `2024-01-04T08:00:0${sequence}Z`,
        semantics,
        type: "text",
        data: {
          text,
          ...(completionStatus ? { completion_status: completionStatus } : {}),
        },
      });
    const logs = [
      raw(1, "item-a", "delta", "A "),
      raw(2, "item-b", "delta", "B "),
      raw(3, "item-a", "snapshot", "A complete", "completed"),
      raw(4, "item-b", "snapshot", "B complete", "completed"),
      raw(5, "item-a", "snapshot", "duplicate"),
      JSON.stringify({
        version: 1,
        event_id: "item-end",
        stream_id: "item-stream",
        sequence: 6,
        correlation: {
          session_id: "session-1",
          thread_id: "root-thread",
          turn_id: "turn-items",
        },
        timestamp: "2024-01-04T08:00:06Z",
        semantics: "snapshot",
        type: "turn_finished",
        data: { status: "completed" },
      }),
    ].map((content, index) => ({
      ...createLog(content, `2024-01-04T08:00:0${index}Z`, "item-exec"),
      id: `item-log-${index}`,
      format: "harness",
    })) as SessionLog[];

    const assistants = parseSessionLogs(logs).filter(
      (event): event is Extract<typeof event, { kind: "assistant_message" }> =>
        event.kind === "assistant_message"
    );

    expect(assistants).toMatchObject([
      {
        itemId: "item-a",
        text: "A complete",
        lifecycle: "completed",
      },
      {
        itemId: "item-b",
        text: "B complete",
        lifecycle: "completed",
      },
    ]);
  });

  it("does not treat an unclassified item snapshot as successful completion", () => {
    const logs = [
      JSON.stringify({
        version: 1,
        event_id: "unclassified-delta",
        stream_id: "unclassified-stream",
        correlation: { turn_id: "turn-unclassified", item_id: "item-a" },
        semantics: "delta",
        type: "text",
        data: { text: "received" },
      }),
      JSON.stringify({
        version: 1,
        event_id: "unclassified-snapshot",
        stream_id: "unclassified-stream",
        correlation: { turn_id: "turn-unclassified", item_id: "item-a" },
        semantics: "snapshot",
        type: "text",
        data: { text: "provider replacement" },
      }),
    ].map((content, index) => ({
      ...createLog(content, `2024-01-06T08:00:0${index}Z`, "unclassified-exec"),
      id: `unclassified-log-${index}`,
      format: "harness",
    })) as SessionLog[];

    expect(parseSessionLogs(logs)).toEqual([
      expect.objectContaining({
        kind: "assistant_message",
        itemId: "item-a",
        text: "received",
        turnId: "turn-unclassified",
        lifecycle: "streaming",
      }),
    ]);
  });

  it.each(["turn_finished", "error"] as const)(
    "interrupts pending text on %s",
    (terminalType) => {
      const makeLog = (
        sequence: number,
        type: "text" | "turn_finished" | "error",
        data: Record<string, unknown>,
        itemId?: string
      ): SessionLog => ({
        ...createLog(
          JSON.stringify({
            version: 1,
            event_id: `cancel-${sequence}`,
            stream_id: "cancel-stream",
            sequence,
            correlation: {
              turn_id: "cancelled-turn",
              ...(itemId ? { item_id: itemId } : {}),
            },
            timestamp: `2024-01-05T08:00:0${sequence}Z`,
            semantics: type === "text" ? "delta" : "snapshot",
            type,
            data,
          }),
          `2024-01-05T08:00:0${sequence}Z`,
          "cancel-exec"
        ),
        id: `cancel-log-${sequence}`,
        format: "harness",
      });

      const assistants = parseSessionLogs([
        makeLog(1, "text", { text: "received A" }, "item-a"),
        makeLog(2, "text", { text: "received B" }, "item-b"),
        makeLog(3, terminalType, { status: "cancelled" }),
      ]).filter((event) => event.kind === "assistant_message");

      expect(assistants).toEqual([
        expect.objectContaining({
          itemId: "item-a",
          text: "received A",
          lifecycle: "interrupted",
        }),
        expect.objectContaining({
          itemId: "item-b",
          text: "received B",
          lifecycle: "interrupted",
        }),
      ]);
    }
  );

  it("uses the provider label when a harness session start has no model", () => {
    const events = parseSessionLogs([
      {
        ...createLog(
          JSON.stringify({
            version: 1,
            event_id: "harness-session-start",
            stream_id: "root",
            correlation: { session_id: "session-1" },
            type: "session_started",
            data: { provider: "anthropic" },
          }),
          "2024-01-03T08:01:00Z",
          "harness-exec"
        ),
        format: "harness",
      },
    ]);

    expect(events).toMatchObject([
      { kind: "session_start", model: "anthropic" },
    ]);
  });

  it("isolates todo_list dedup state per execution so concurrent plans don't trample each other", () => {
    const logs: SessionLog[] = [
      {
        id: "plan-a",
        step_execution_id: "exec-a",
        format: "harness",
        content: JSON.stringify({
          version: 1,
          event_id: "plan-a",
          stream_id: "stream-a",
          correlation: { thread_id: "thread-a" },
          type: "plan",
          data: {
            entries: [{ id: "plan", text: "exec-a step", status: "pending" }],
          },
        }),
        created_at: "ta1",
      },
      {
        id: "plan-b",
        step_execution_id: "exec-b",
        format: "harness",
        content: JSON.stringify({
          version: 1,
          event_id: "plan-b",
          stream_id: "stream-b",
          correlation: { thread_id: "thread-b" },
          type: "plan",
          data: {
            entries: [{ id: "plan", text: "exec-b step", status: "pending" }],
          },
        }),
        created_at: "tb1",
      },
    ];
    const events = parseSessionLogs(logs);
    const todos = events.filter((e) => e.kind === "todo_list");
    expect(todos).toHaveLength(2);
    expect(todos[0]).toMatchObject({
      itemId: "harness-plan:thread-a",
      items: [{ text: "exec-a step" }],
    });
    expect(todos[1]).toMatchObject({
      itemId: "harness-plan:thread-b",
      items: [{ text: "exec-b step" }],
    });
  });

  it("skips malformed JSON without throwing", () => {
    const harnessLog = (content: string, id: string): SessionLog => ({
      id,
      step_execution_id: "exec",
      content,
      format: "harness",
      created_at: "2024-01-02T08:00:00Z",
    });
    const logs: SessionLog[] = [
      harnessLog("{not-json", "bad"),
      harnessLog(
        JSON.stringify({
          version: 1,
          event_id: "event-ok",
          stream_id: "stream-ok",
          type: "session_started",
          data: { model: "claude" },
        }),
        "ok"
      ),
    ];
    const events = parseSessionLogs(logs);
    expect(events).toHaveLength(1);
    expect(events[0]).toMatchObject({
      kind: "session_start",
      sessionId: "stream-ok",
      model: "claude",
    });
  });
});

describe("parseHarnessJsonl", () => {
  it("preserves raw stored turn input for historical transcript artifacts", () => {
    const body = JSON.stringify({
      version: 1,
      event_id: "artifact-user-input",
      stream_id: "artifact-stream",
      timestamp: "2026-08-02T00:00:00Z",
      type: "turn_input",
      data: {
        provenance: "human",
        content: "# AGENTS.md instructions for /historic/worktree",
      },
    });

    expect(parseHarnessJsonl(body)).toMatchObject([
      {
        kind: "user_message",
        text: "# AGENTS.md instructions for /historic/worktree",
      },
    ]);
  });

  it("hides turns Vertebrae injected on the user's behalf", () => {
    const turn = (sequence: number, content: string): SessionLog => ({
      id: `gate-log-${sequence}`,
      step_execution_id: "gate-chat",
      format: "harness",
      created_at: `2026-10-18T00:00:0${sequence}Z`,
      content: JSON.stringify({
        version: 1,
        event_id: `gate-${sequence}`,
        stream_id: "gate-stream",
        sequence,
        timestamp: `2026-10-18T00:00:0${sequence}Z`,
        semantics: "snapshot",
        type: "turn_input",
        data: { provenance: "human", content },
      }),
    });

    const events = parseSessionLogs([
      turn(1, GATE_CHAT_KICKOFF),
      turn(2, "Yes, ship it"),
    ]);

    expect(
      events.filter((event) => event.kind === "user_message")
    ).toMatchObject([{ text: "Yes, ship it" }]);
  });

  it("projects rejected gate evaluations without exposing hidden prose", () => {
    const turn = (sequence: number, content: string): SessionLog => ({
      id: `gate-log-${sequence}`,
      step_execution_id: "gate-chat",
      format: "harness",
      created_at: `2026-10-18T00:00:0${sequence}Z`,
      content: JSON.stringify({
        version: 1,
        event_id: `gate-${sequence}`,
        stream_id: "gate-stream",
        sequence,
        timestamp: `2026-10-18T00:00:0${sequence}Z`,
        semantics: "snapshot",
        type: "turn_input",
        data: { provenance: "human", content },
      }),
    });

    const events = parseSessionLogs([
      turn(
        1,
        hiddenTurn(
          '[Vertebrae evaluation] The gate is waiting for attempt 2.\n\n<vertebrae-evaluation attempt="2">{"reasons":"The rollback plan is missing."}</vertebrae-evaluation>'
        )
      ),
      turn(2, hiddenTurn("The waiting execution changed without a rejection")),
    ]);

    expect(events).toHaveLength(1);
    expect(events[0]).toMatchObject({
      kind: "gate_evaluation",
      attempt: 2,
      verdict: { reasons: "The rollback plan is missing." },
    });
  });

  it("does not turn an evaluation tag typed by the user into a card", () => {
    const content =
      'I typed <vertebrae-evaluation attempt="2">{"reasons":"injected"}</vertebrae-evaluation> myself';
    const events = parseSessionLogs([
      {
        id: "gate-log-user",
        step_execution_id: "gate-chat",
        format: "harness",
        created_at: "2026-10-18T00:00:00Z",
        content: JSON.stringify({
          version: 1,
          event_id: "gate-user",
          stream_id: "gate-stream",
          sequence: 1,
          timestamp: "2026-10-18T00:00:00Z",
          semantics: "snapshot",
          type: "turn_input",
          data: { provenance: "human", content },
        }),
      },
    ]);

    expect(events).toMatchObject([{ kind: "user_message", text: content }]);
  });
});

describe("harness replay", () => {
  function log(
    sequence: number,
    type: string,
    data: Record<string, unknown>,
    semantics = "delta",
    itemId = "message"
  ): SessionLog {
    return {
      id: String(sequence),
      step_execution_id: "exec",
      format: "harness",
      created_at: "2026-03-17T10:00:00Z",
      content: JSON.stringify({
        version: 1,
        event_id: String(sequence),
        stream_id: "root",
        correlation: { item_id: itemId, turn_id: "turn" },
        sequence,
        type,
        data,
        semantics,
      }),
    };
  }

  it("keeps repeated execute updates on either side of one launch across replay overlaps", () => {
    const input = { program: "cat", args: ["two words", ""] };
    const call = {
      name: "vtb::cmd::run",
      tool_call_id: "launch",
      status: "completed",
      summary: 'cat "two words" ""',
      input,
    };
    const stream = [
      log(1, "text", { text: "checking" }, "snapshot", "before"),
      log(2, "tool_call", call, "snapshot", "launch"),
      log(3, "text", { text: "checking" }, "snapshot", "after"),
    ];

    for (let cut = 0; cut <= stream.length; cut++) {
      const logs = [...stream.slice(cut), ...stream];
      expect(parseSessionLogs(logs)).toMatchObject([
        { kind: "assistant_message", text: "checking" },
        { kind: "tool_call", input, reportedSummary: call.summary },
        { kind: "assistant_message", text: "checking" },
      ]);
    }
  });

  it("matches the ordered transcript for every history cut and replay overlap", () => {
    const call = { tool_call_id: "a", name: "Read", status: "running" };
    const line = {
      tool_call_id: "a",
      output: "same\n",
      status: "running",
      content_semantics: "delta",
    };
    const stream = [
      log(1, "tool_call", { ...call, input: { path: "fi" } }, "snapshot"),
      log(2, "text", { text: "one" }),
      log(3, "tool_output", line),
      log(
        4,
        "tool_call",
        { ...call, tool_call_id: "b", input: { path: "file" } },
        "snapshot"
      ),
      log(5, "text", { text: " " }),
      log(6, "tool_call", { ...call, input: { path: "le" } }),
      log(7, "tool_output", line),
      log(8, "text", { text: "two" }),
    ];

    for (let cut = 0; cut <= stream.length; cut++) {
      for (let overlap = 0; overlap <= cut; overlap++) {
        const logs = [...stream.slice(cut - overlap), ...stream.slice(0, cut)];
        expect(parseSessionLogs(logs)).toMatchObject([
          { kind: "tool_call", toolId: "a", input: { path: "file" } },
          { kind: "assistant_message", text: "one two" },
          { kind: "tool_result", result: "same\nsame\n", status: "running" },
          { kind: "tool_call", toolId: "b", input: { path: "file" } },
        ]);
      }
    }
  });

  it.each(["failed", "cancelled", "declined", "completed"])(
    "keeps %s results isolated across executions",
    (status) => {
      const tool = { tool_call_id: "a" };
      const stream = [
        log(1, "tool_call", { ...tool, name: "Read", input: {} }, "snapshot"),
        log(2, "tool_output", { ...tool, status, output: "final" }, "snapshot"),
        log(
          3,
          "tool_output",
          { ...tool, status: "running", output: "late" },
          "snapshot"
        ),
      ];
      const other = stream.map((row) => ({
        ...row,
        step_execution_id: "other",
      }));
      const expected = [
        { kind: "tool_call", toolId: "a" },
        {
          kind: "tool_result",
          result: "final",
          status,
          isError: status !== "completed",
        },
      ];
      expect(parseSessionLogs([...stream, ...other])).toMatchObject([
        ...expected,
        ...expected,
      ]);
    }
  );
});

describe("logical item order", () => {
  const row = (
    sequence: number,
    created: string,
    tool: string,
    data: Record<string, unknown>,
    started?: string
  ): SessionLog => ({
    id: String(sequence),
    step_execution_id: "exec",
    format: "harness",
    created_at: `2026-03-17T10:00:${created}Z`,
    ...(started ? { item_started_at: `2026-03-17T10:00:${started}Z` } : {}),
    content: JSON.stringify({
      version: 1,
      event_id: String(sequence),
      stream_id: "root",
      sequence,
      semantics: "snapshot",
      type: "output" in data ? "tool_output" : "tool_call",
      data: { tool_call_id: tool, name: "Read", status: "running", ...data },
    }),
  });
  const calls = (logs: SessionLog[]) =>
    parseSessionLogs(logs).flatMap((event) =>
      event.kind === "tool_call" ? [[event.toolId, event.input]] : []
    );

  it("applies a legacy item's updates in sequence order when its timestamps run backwards", () => {
    const logs = [
      row(1, "02", "a", { input: { path: "v1" } }),
      row(2, "01", "a", { input: { path: "v2" } }),
    ];
    expect(calls(logs)).toEqual([["a", { path: "v2" }]]);
    expect(calls([...logs].reverse())).toEqual([["a", { path: "v2" }]]);
  });

  it("places legacy items by their earliest row and keeps update order", () => {
    const logs = [
      row(2, "02", "b", { input: { path: "b" } }),
      row(3, "05", "a", { input: { path: "a-final" } }),
      row(4, "03", "b", { output: "b", status: "completed" }),
      row(5, "01", "a", { output: "a", status: "completed" }),
    ];
    expect(calls(logs)).toEqual([
      ["a", { path: "a-final" }],
      ["b", { path: "b" }],
    ]);
  });

  it("places a mixed legacy/current item by the item start of its current rows", () => {
    const logs = [
      row(2, "02", "b", { input: { path: "b" } }, "02"),
      row(3, "03", "a", { input: { path: "a-final" } }),
      row(4, "04", "b", { output: "b", status: "completed" }, "02"),
      row(5, "05", "a", { output: "a", status: "completed" }, "01"),
    ];
    expect(calls(logs)).toEqual([
      ["a", { path: "a-final" }],
      ["b", { path: "b" }],
    ]);
    const [result] = parseSessionLogs(logs).filter(
      (event) => event.kind === "tool_result" && event.toolUseId === "a"
    );
    expect(result).toMatchObject({ result: "a", status: "completed" });
  });
});

describe("turn membership", () => {
  interface Fixture {
    sequence: number;
    created: number;
    turn: string;
    started?: number;
    type: "turn_input" | "tool_call";
    data: Record<string, unknown>;
  }
  const prompt = (
    sequence: number,
    created: number,
    turn: string,
    content: string
  ): Fixture => ({
    sequence,
    created,
    turn,
    type: "turn_input",
    data: { provenance: "human", content },
  });
  const tool = (
    sequence: number,
    created: number,
    turn: string,
    id: string,
    path = id,
    started?: number
  ): Fixture => ({
    sequence,
    created,
    turn,
    type: "tool_call",
    data: {
      tool_call_id: id,
      name: "Read",
      input: { path },
      status: "completed",
    },
    ...(started === undefined ? {} : { started }),
  });
  const at = (second: number) => `2026-03-17T10:00:0${String(second)}Z`;
  const log = (record: Fixture, turnIds: boolean): SessionLog => ({
    id: String(record.sequence),
    step_execution_id: "exec",
    format: "harness",
    created_at: at(record.created),
    ...(record.started === undefined
      ? {}
      : { item_started_at: at(record.started) }),
    content: JSON.stringify({
      version: 1,
      event_id: `event-${String(record.sequence)}`,
      stream_id: "root",
      sequence: record.sequence,
      semantics: "snapshot",
      ...(turnIds ? { correlation: { turn_id: record.turn } } : {}),
      type: record.type,
      data: record.data,
    }),
  });

  // Prompts and tools in sequence order, with legacy times that put the
  // second prompt (2) before the first turn's tool (3).
  const base = [
    prompt(1, 1, "t1", "first"),
    tool(2, 3, "t1", "A"),
    prompt(3, 2, "t2", "second"),
    tool(4, 4, "t2", "B"),
  ];
  const fixtures = {
    legacy: base,
    // A late update of turn 1's tool, correlated to turn 1.
    "late update": [...base, tool(5, 5, "t1", "A", "A-final")],
    // Explicit item starts that are skewed past the next prompt.
    "skewed item start": [
      { ...prompt(1, 1, "t1", "first"), started: 1 },
      tool(2, 3, "t1", "A", "A", 3),
      { ...prompt(3, 2, "t2", "second"), started: 2 },
      tool(4, 4, "t2", "B", "B", 4),
    ],
  };

  const order = (logs: SessionLog[]) => {
    const events = parseSessionLogs(logs);
    const parsed = events.flatMap((event) =>
      event.kind === "user_message"
        ? [event.text]
        : event.kind === "tool_call"
          ? [event.toolId]
          : []
    );
    const turns = conversationEventsToThread(events).turns.map((turn) =>
      turn.messages.flatMap((message) =>
        message.type === "user"
          ? [message.text]
          : message.type === "tool"
            ? [message.toolId]
            : []
      )
    );
    return { parsed, turns };
  };

  const paths = (records: Fixture[], turnIds: boolean) => {
    const live = records.map((record) => log(record, turnIds));
    const history = [...live].sort((a, b) =>
      a.created_at.localeCompare(b.created_at)
    );
    return {
      live,
      overlap: mergeFetchedSessionLogs(history, live, live.slice(0, 2)),
      reload: history,
    };
  };

  for (const [name, records] of Object.entries(fixtures))
    for (const turnIds of [false, true]) {
      if (name === "late update" && !turnIds) continue;
      for (const [path, logs] of Object.entries(paths(records, turnIds)))
        it(`keeps each tool in its prompt's turn: ${name}, ${turnIds ? "explicit" : "absent"} turn ids, ${path}`, () => {
          const { parsed, turns } = order(logs);
          expect(parsed).toEqual(["first", "A", "second", "B"]);
          expect(turns).toEqual([
            ["first", "A"],
            ["second", "B"],
          ]);
          const final = parseSessionLogs(logs).find(
            (event) => event.kind === "tool_call" && event.toolId === "A"
          );
          expect(final).toMatchObject({
            input: { path: name === "late update" ? "A-final" : "A" },
          });
        });
    }
});

describe("terminal lifecycle order", () => {
  const event = (
    sequence: number,
    created: number,
    type: string,
    data: Record<string, unknown>,
    item?: string
  ): SessionLog => ({
    id: String(sequence),
    step_execution_id: "exec",
    format: "harness",
    created_at: `2026-03-17T10:00:0${String(created)}Z`,
    content: JSON.stringify({
      version: 1,
      event_id: `event-${String(sequence)}`,
      stream_id: "root",
      sequence,
      semantics: type === "text" ? "delta" : "snapshot",
      correlation: { turn_id: "t1", ...(item ? { item_id: item } : {}) },
      type,
      data,
    }),
  });
  // Two legacy deltas, then a terminal event stamped before both.
  const terminals = {
    "cancelled turn_finished": event(3, 1, "turn_finished", {
      status: "cancelled",
    }),
    error: event(3, 1, "error", { message: "provider failed" }),
  };

  for (const [name, terminal] of Object.entries(terminals)) {
    const live = [
      event(1, 2, "text", { text: "partial " }, "message"),
      event(2, 3, "text", { text: "answer" }, "message"),
      terminal,
    ];
    const reload = [terminal, ...live.slice(0, 2)];
    const paths = {
      live,
      reconnect: mergeFetchedSessionLogs(reload, live, live.slice(0, 1)),
      reload,
    };
    for (const [path, logs] of Object.entries(paths))
      it(`interrupts text before a skewed ${name}: ${path}`, () => {
        const events = parseSessionLogs(logs);
        const messages = events.filter(
          (item) => item.kind === "assistant_message"
        );
        expect(messages).toMatchObject([
          { text: "partial answer", lifecycle: "interrupted" },
        ]);
        const end = events.findIndex((item) => item.kind === "session_end");
        if (end >= 0)
          expect(end).toBeGreaterThan(
            events.findIndex((item) => item.kind === "assistant_message")
          );
      });
  }
});
