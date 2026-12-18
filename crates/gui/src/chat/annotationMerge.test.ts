import { describe, expect, it } from "vitest";
import { type LocalChatAnnotation } from "../bindings";
import { required } from "../test/required";
import { mergeToolAnnotations, toolAnnotationEntries } from "./toolAnnotations";

function annotation(
  sessionId: string,
  toolId: string,
  kind: string,
  payload: LocalChatAnnotation["payload"] = {}
): LocalChatAnnotation {
  return {
    session_id: sessionId,
    tool_id: toolId,
    kind,
    payload,
    recorded_at: "2026-10-28T00:00:00Z",
  };
}

describe("tool annotation helpers", () => {
  it("resolve a repeated tool id and kind to the last entry", () => {
    const first = annotation("chat-1", "tool-1", "worktree_delta", { v: 1 });
    const other = annotation("chat-1", "tool-1", "future_kind", { v: 2 });
    const latest = annotation("chat-1", "tool-1", "worktree_delta", { v: 3 });

    const merged = mergeToolAnnotations("chat-1", undefined, [first, other, latest]);

    expect(merged).toEqual({
      "tool-1": { worktree_delta: latest, future_kind: other },
    });
    expect(toolAnnotationEntries(merged)).toEqual([latest, other]);
  });

  it("ignore entries recorded for another session", () => {
    const foreign = annotation("chat-2", "tool-1", "worktree_delta");

    expect(mergeToolAnnotations("chat-1", undefined, [foreign])).toEqual({});
  });
});

it("keeps turn, association and legacy tool annotations with identical IDs separate", () => {
  const tool = annotation("chat-1", "same", "worktree_history", {
    state: "tool",
  });
  const turn = {
    ...annotation("chat-1", "", "worktree_history", { state: "turn" }),
    subject: { kind: "turn" as const, id: "same" },
  };
  const association = {
    ...turn,
    subject: { kind: "association" as const, id: "same" },
  };
  const merged = mergeToolAnnotations("chat-1", undefined, [tool, turn, association]);
  expect(required(merged.same).worktree_history).toEqual(tool);
  expect(required(merged['["turn","same"]']).worktree_history).toEqual(turn);
  expect(required(merged['["association","same"]']).worktree_history).toEqual(association);
});

it("keeps the first durable turn identity and capture while allowing ordinary tool updates", () => {
  const turn = {
    ...annotation("chat-1", "", "worktree_history", {
      worktree: "/original",
      state: "ready",
    }),
    subject: { kind: "turn" as const, id: "one" },
  };
  const origin = { ...turn, kind: "worktree_origin" };
  const later = { ...turn, payload: { worktree: "/later", state: "ready" } };
  const first = mergeToolAnnotations("chat-1", undefined, [origin, turn]);
  const next = mergeToolAnnotations("chat-1", first, [{ ...origin, payload: { worktree: "/later" } }, later]);
  expect(required(next['["turn","one"]']).worktree_history).toEqual(turn);
  expect(required(next['["turn","one"]']).worktree_origin).toEqual(origin);
  const tool = annotation("chat-1", "tool", "worktree_delta", { version: 1 });
  expect(
    required(
      required(mergeToolAnnotations("chat-1", undefined, [tool, { ...tool, payload: { version: 2 } }]).tool)
        .worktree_delta
    ).payload
  ).toEqual({ version: 2 });
});
