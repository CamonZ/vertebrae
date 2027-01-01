import { describe, expect, it } from "vitest";
import { type LocalChatAnnotation } from "../bindings";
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
