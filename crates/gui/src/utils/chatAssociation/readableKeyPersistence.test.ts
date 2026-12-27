import { describe, expect, it } from "vitest";
import type { AssociationEntity, AssociationResult } from "../../bindings";
import { emptyChatAssociation } from "./defaultWorktree";
import { applyAssociationResult, readRecord, type AssociationEvent } from "./state";

const ENTITIES: readonly AssociationEntity[] = [
  { id: "f17de40f-4496-4d22-8edf-9c2192f4e860", title: "Readable key epic", level: "epic" },
  { id: "32fcee8a-20cd-4301-9d8a-748ab49e95d9", title: "Readable key ticket", level: "ticket" },
  { id: "97a3edab-5e4a-40a8-b580-19708657a222", title: "Readable key task", level: "task" },
];

describe("readable key association persistence", () => {
  it.each(ENTITIES)("persists canonical UUID on reopen for $level", (entity) => {
    const event: AssociationEvent = {
      kind: "user",
      messageIndex: 0,
      text: "Work on VTB-123",
      timestamp: "2026-12-27T00:00:00.000Z",
      n: 0,
    };
    const result: AssociationResult = {
      selection: { kind: "entity", ...entity },
      worktree: null,
      worktrees: [],
      create_worktree: false,
      create_ticket: false,
      diagnostic: null,
    };
    const next = { ...emptyChatAssociation };
    applyAssociationResult(next, event, { result, failure: null, diagnostic: null }, 0);

    const persisted: unknown = JSON.parse(JSON.stringify(next));
    const reopened = readRecord(persisted);
    expect(reopened.ticketId).toBe(entity.id);
    expect(reopened.ticketTitle).toBe(entity.title);
    expect(reopened.entityLevel).toBe(entity.level);
  });
});
