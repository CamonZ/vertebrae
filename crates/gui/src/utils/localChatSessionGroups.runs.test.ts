import { describe, expect, it } from "vitest";
import { createMockTaskRun } from "../test/test-utils";
import type { LocalChatSessionSummary } from "./localChatPersistence";
import { localChatGroupRows, type LocalChatRunRow } from "./localChatSessionGroups";

const session = (
  id: string,
  ticketId: string | null,
  updatedAt: string
): LocalChatSessionSummary =>
  ({
    id,
    label: id,
    title: null,
    harness: "claude",
    createdAt: updatedAt,
    updatedAt,
    projectPath: "/repo",
    providerResumeId: null,
    messageCount: 1,
    lifecycle: "idle",
    association: ticketId ? { ticketId } : null,
  }) as LocalChatSessionSummary;

const runRow = (id: string, taskId: string, updatedAt: string): LocalChatRunRow => ({
  id,
  taskId,
  run: createMockTaskRun({ id, task_id: taskId, updated_at: updatedAt }),
  label: "Run",
  updatedAt,
  completed: false,
});

describe("localChatGroupRows", () => {
  it("interleaves sessions and runs newest first", () => {
    const rows = localChatGroupRows({
      sessions: [session("s-new", "t", "2026-01-03T00:00:00Z"), session("s-old", "t", "2026-01-01T00:00:00Z")],
      runs: [runRow("r-mid", "t", "2026-01-02T00:00:00Z")],
    });
    expect(rows.map((r) => (r.kind === "session" ? r.session.id : r.run.id))).toEqual(["s-new", "r-mid", "s-old"]);
  });
});
