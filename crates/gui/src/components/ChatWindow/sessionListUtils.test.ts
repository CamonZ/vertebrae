import { required } from "../../test/required";
import { describe, it, expect, vi } from "vitest";
import {
  buildSpawnOutline,
  buildHistoryChildOutlines,
  mergeChildOutlineGroups,
  isAgentSpawnTool,
  parseToolInput,
  stringValue,
  formatSessionTime,
  formatSessionModel,
  scrollToSpawn,
  LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT,
} from "./sessionListUtils";
import type { ChatMessage } from "../../stores/chatStore";
import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";

const toolCall = (overrides: Partial<Extract<ChatMessage, { kind: "tool_call" }>> = {}): Extract<ChatMessage, { kind: "tool_call" }> => ({
  kind: "tool_call", toolName: "agent", toolId: "tool-1", input: '{"description": "Run tests"}',
  timestamp: "2024-01-01T12:00:00Z", ...overrides,
});

const summary = (overrides: Partial<LocalChatSessionSummary> = {}): LocalChatSessionSummary => ({
  id: "s1", label: "Chat", harness: "claude", createdAt: "2024-01-01T00:00:00Z",
  updatedAt: "2024-01-01T00:00:00Z", projectPath: null, providerResumeId: null,
  messageCount: 1, lifecycle: "idle", ...overrides,
});

describe("sessionListUtils primitives", () => {
  it.each([
    ["2024-06-15T10:00:00Z", /^[A-Z][a-z]{2} \d+$/],
    ["not-a-date", /^$/],
    ["", /^$/],
  ])("formatSessionTime(%j)", (input, pattern) => {
    expect(formatSessionTime(input)).toMatch(pattern);
  });

  it.each([
    [{ model: "claude-sonnet-4" }, "sonnet-4"],
    [{ model: undefined, selectedModelId: "gpt-4o" }, "gpt-4o"],
    [{}, "Chat"],
    [{ model: "  " }, "Chat"],
    [{ model: "  sonnet  " }, "sonnet"],
  ])("formatSessionModel(%j) -> %s", (overrides, expected) => {
    expect(formatSessionModel(summary(overrides))).toBe(expected);
  });

  it.each([
    ["agent", true], ["task", true], ["Agent", true], ["TASK", true],
    ["write", false], ["read", false], ["bash", false],
  ])("isAgentSpawnTool(%j) -> %s", (name, expected) => {
    expect(isAgentSpawnTool(name)).toBe(expected);
  });

  it.each([
    ['{"key": "value"}', { key: "value" }],
    ["not-json", {}], ["[1, 2, 3]", {}], ["42", {}], ["null", {}], ["", {}],
  ])("parseToolInput(%j)", (input, expected) => {
    expect(parseToolInput(input)).toEqual(expected);
  });

  it("stringValue trims strings and returns empty for non-strings", () => {
    expect(stringValue("  hello  ")).toBe("hello");
    for (const v of [42, null, undefined, {}, true]) expect(stringValue(v)).toBe("");
  });
});

describe("buildSpawnOutline", () => {
  it("extracts spawn calls with fallbacks and filters non-spawn / sub-agent / non-tool messages", () => {
    const messages: ChatMessage[] = [
      { kind: "user", text: "hello", timestamp: "2024-01-01T00:00:00Z" },
      toolCall({ toolId: "s1", toolName: "agent", input: '{"description": "Run worker", "subagent_type": "worker"}' }),
      toolCall({ toolId: "s2", toolName: "task", input: '{"description": "Run tests"}' }),
      toolCall({ toolId: "s3", toolName: "agent", input: '{"subagent_type": "worker"}' }),
      toolCall({ toolId: "ignore-tool", toolName: "write" }),
      toolCall({ toolId: "ignore-child", toolName: "agent", parentToolUseId: "parent-1" }),
    ];
    expect(buildSpawnOutline(messages)).toEqual([
      { id: "s1", spawnId: "s1", label: "Run worker", detail: "worker" },
      { id: "s2", spawnId: "s2", label: "Run tests", detail: "task" },
      { id: "s3", spawnId: "s3", label: "Agent", detail: "worker" },
    ]);
  });

  it.each([
    [
      "receiver_agents & aliases",
      [toolCall({
        toolId: "sp1", toolName: "Agent",
        input: JSON.stringify({
          receiver_agents: [
            { thread_id: "t-p", agent_nickname: "Pasteur", agent_role: "reviewer" },
            { agent_id: "t-h", nickname: "Hegel", role: "tester" },
          ],
        }),
      })],
      [
        { id: "sp1:t-p", spawnId: "sp1", threadId: "t-p", label: "Pasteur", detail: "reviewer" },
        { id: "sp1:t-h", spawnId: "sp1", threadId: "t-h", label: "Hegel", detail: "tester" },
      ],
    ],
    [
      "agent_statuses & single-agent merged metadata",
      [toolCall({
        toolId: "sp1", toolName: "Agent",
        input: JSON.stringify({
          agent_nickname: "Agent bd0d74f", agent_role: "explorer",
          receiver_thread_ids: ["tid-1"],
          agent_statuses: [{ agent_nickname: "Agent bd0d74f", status: "pending_init" }],
          agents_states: { "tid-1": { status: "pending_init" } },
        }),
      })],
      [{ id: "sp1:tid-1", spawnId: "sp1", threadId: "tid-1", label: "Agent bd0d74f", detail: "pending_init" }],
    ],
    [
      "wait_agent merges into original spawn row",
      [
        toolCall({ toolId: "sp1", toolName: "Agent", input: JSON.stringify({ collab_tool: "spawnAgent", receiver_thread_ids: ["tid-2"], agent_statuses: [{ thread_id: "tid-2", status: "pending_init" }] }) }),
        toolCall({ toolId: "w1", toolName: "agent", input: JSON.stringify({ collab_tool: "wait_agent", receiver_thread_ids: ["tid-2"], agent_statuses: [{ thread_id: "tid-2", nickname: "Hegel", status: "completed" }] }) }),
      ],
      [{ id: "sp1:tid-2", spawnId: "sp1", threadId: "tid-2", label: "Hegel", detail: "completed" }],
    ],
    [
      "suffix-only pending row merges with later nickname",
      [
        toolCall({ toolId: "sp1", toolName: "Agent", input: JSON.stringify({ collab_tool: "spawnAgent", agent_nickname: "Agent 415725e6", agent_statuses: [{ agent_nickname: "Agent 415725e6", status: "pending_init" }] }) }),
        toolCall({ toolId: "w1", toolName: "agent", input: JSON.stringify({ collab_tool: "wait_agent", receiver_thread_ids: ["019f1cae-0000-0000-0000-0000415725e6"], agent_statuses: [{ thread_id: "019f1cae-0000-0000-0000-0000415725e6", nickname: "Mencius", status: "completed" }] }) }),
      ],
      [{ id: "sp1:Agent 415725e6", spawnId: "sp1", threadId: "019f1cae-0000-0000-0000-0000415725e6", label: "Mencius", detail: "completed" }],
    ],
  ])("handles Codex metadata (%s)", (_name, messages, expected) => {
    expect(buildSpawnOutline(messages)).toEqual(expected);
  });
});

describe("scrollToSpawn & history child lineage", () => {
  it("dispatches custom scroll event with session and spawn IDs", () => {
    const handler = vi.fn();
    window.addEventListener(LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT, handler);
    scrollToSpawn("session-1", "spawn-1");
    expect((required(handler.mock.calls[0])[0] as CustomEvent).detail).toEqual({ sessionId: "session-1", spawnId: "spawn-1" });
    window.removeEventListener(LOCAL_CHAT_SCROLL_TO_SPAWN_EVENT, handler);
  });

  it("groups nested children, keeps orphan/cyclic/cross-provider isolated, and merges catalog descendants", () => {
    const outlines = buildHistoryChildOutlines([
      summary({ id: "root", harness: "codex", providerResumeId: "r" }),
      summary({ id: "child", harness: "codex", providerResumeId: "c", providerParentResumeId: "r" }),
      summary({ id: "nested", harness: "codex", providerResumeId: "n", providerParentResumeId: "c" }),
      summary({ id: "catalog-only", title: "Catalog child", parentChatId: "root", providerResumeId: null }),
      summary({ id: "orphan", harness: "codex", providerResumeId: "o", providerParentResumeId: "missing" }),
      summary({ id: "c1", harness: "codex", providerResumeId: "a", providerParentResumeId: "b" }),
      summary({ id: "c2", harness: "codex", providerResumeId: "b", providerParentResumeId: "a" }),
      summary({ id: "other", harness: "claude", providerResumeId: "x", providerParentResumeId: "r" }),
    ]);
    expect(outlines.get("root")?.map((r) => [r.threadId, r.depth])).toEqual([["c", 0], ["n", 1], [undefined, 0]]);
    expect(outlines.get("root")?.find((r) => r.sessionId === "catalog-only")).toMatchObject({ label: "Catalog child", depth: 0 });
    expect(outlines.get("child")?.map((r) => r.threadId)).toEqual(["n"]);
    for (const id of ["orphan", "c1", "c2", "other"]) expect(outlines.get(id)).toEqual([]);

    const row = (id: string, depth: number) => ({ id, depth, spawnId: id, threadId: id, label: id, detail: "" });
    const groups = mergeChildOutlineGroups([row("first", 0), row("second", 0)], [row("first", 0), row("nested", 1)]);
    expect(groups.map((g) => g.map(({ id, depth }) => [id, depth]))).toEqual([[["first", 0], ["nested", 1]], [["second", 0]]]);
  });
});
