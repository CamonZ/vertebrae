import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { Level, Task } from "../../bindings";
import { createMockTask } from "../../test/test-utils";
import { draftEscape, draftFollowUp, enclosingEpicId, isDraftTouched, newDraft } from "./taskDraft";

const LEVELS: Level[] = ["epic", "ticket", "task"];

function drawTasks(tc: hegel.TestCase): Task[] {
  const size = tc.draw(gs.integers({ minValue: 0, maxValue: 10 }));

  return Array.from({ length: size }, (_, index) => {
    const parent = tc.draw(gs.integers({ minValue: -1, maxValue: size - 1 }));
    return createMockTask({
      id: `t${String(index)}`,
      level: tc.draw(gs.sampledFrom(LEVELS)),
      parent_id: parent < 0 ? null : `t${String(parent)}`,
    });
  });
}

function referenceEpic(id: string | null, tasks: readonly Task[], visited: readonly string[] = []): string | null {
  const task = tasks.find((candidate) => candidate.id === id);
  if (!task || visited.includes(task.id)) return null;
  if (task.level === "epic") return task.id;
  return referenceEpic(task.parent_id ?? null, tasks, [...visited, task.id]);
}

describe("task drafts", () => {
  test("a draft is a ticket prefilled with the epic enclosing the selected task, even through cycles", () => {
    hegel.test((tc) => {
      const tasks = drawTasks(tc);
      const selected = tasks.length > 0 && tc.draw(gs.booleans()) ? tc.draw(gs.sampledFrom(tasks)).id : null;

      expect(newDraft(enclosingEpicId(selected, tasks))).toMatchObject({ level: "ticket", parentId: referenceEpic(selected, tasks) });
    }, { testCases: 300 });
  });

  test("Escape closes an untouched draft at once and a touched one only on the second press", () => {
    hegel.test((tc) => {
      const initial = newDraft(tc.draw(gs.sampledFrom([null, "e1"])));
      const draft = {
        ...initial,
        title: tc.draw(gs.sampledFrom(["", "  ", "Ship it"])),
        description: tc.draw(gs.sampledFrom(["", "Why"])),
        parentId: tc.draw(gs.sampledFrom([initial.parentId, "e2"])),
        priority: tc.draw(gs.sampledFrom([null, "high" as const])),
        tags: tc.draw(gs.sampledFrom([[], ["ui"]])),
      };
      const touched = isDraftTouched(draft, initial);
      const expectedTouched =
        draft.title.trim() !== "" || draft.description !== "" || draft.parentId !== initial.parentId || draft.priority !== null || draft.tags.length > 0;

      expect(touched).toBe(expectedTouched);
      expect(draftEscape(touched, false)).toBe(touched ? "confirm" : "close");
      expect(draftEscape(touched, true)).toBe("close");
    }, { testCases: 200 });
  });

  test("creation only follows up with an update when a priority or tags were chosen, without touching other fields", () => {
    hegel.test((tc) => {
      const draft = {
        ...newDraft(null),
        description: tc.draw(gs.sampledFrom(["", " Why "])),
        priority: tc.draw(gs.sampledFrom([null, "low" as const, "critical" as const])),
        tags: tc.draw(gs.sampledFrom([[], ["ui"], ["ui", "backend"]])),
      };
      const followUp = draftFollowUp(draft);

      if (draft.priority === null && draft.tags.length === 0) {
        expect(followUp).toBeNull();
        return;
      }

      expect(followUp).toEqual({
        title: null,
        description: draft.description.trim() || null,
        priority: draft.priority,
        add_tags: draft.tags,
        remove_tags: [],
        level: null,
        archived: null,
        worktree: null,
      });
    }, { testCases: 200 });
  });
});
