import { describe, expect, it } from "vitest";
import type { TaskFilterOptions } from "../bindings";
import { createMockTask, createMockTaskRun, createMockTaskRunControls } from "../test/test-utils";
import { mergeTask, taskMatchesFilter, taskRunControlsEqual } from "./taskMerge";

const taskFilter = (overrides: Partial<TaskFilterOptions>): TaskFilterOptions => ({
  step_names: null,
  levels: null,
  tags: null,
  root_only: null,
  children_of: null,
  search: null,
  workflow_id: null,
  step_id: null,
  ...overrides,
});

describe("taskMerge helpers", () => {
  it("preserves hydrated fields when omitted and overwrites with explicit empty arrays", () => {
    const sections = [{ type: "checklist_item" as const, content: "Keep", order: 1, done: false, done_at: null }];
    const refs = [{ path: "src/main.rs", line_start: 4, line_end: 9, name: "main", description: "entrypoint" }];
    const existing = createMockTask({
      id: "task-1",
      title: "Before",
      sections,
      refs,
      dependency_ids: ["dep-1"],
      tags: ["frontend"],
    });
    const update = createMockTask({ id: existing.id, title: "After", description: "Updated description" });
    delete update.sections;
    delete update.refs;
    delete update.dependency_ids;
    delete update.tags;
    expect(mergeTask(existing, update)).toEqual({
      ...existing,
      ...update,
      sections,
      refs,
      dependency_ids: ["dep-1"],
      tags: ["frontend"],
    });

    const cleared = createMockTask({ id: existing.id, sections: [], refs: [], dependency_ids: [], tags: [] });
    expect(mergeTask(existing, cleared)).toMatchObject({
      id: existing.id,
      sections: [],
      refs: [],
      dependency_ids: [],
      tags: [],
    });
  });

  it("matches backend filters and rejects archived tasks or mismatches", () => {
    const task = createMockTask({
      id: "task-visible",
      title: "Implement Cache Patch",
      description: "Preserve hydrated payloads",
      level: "ticket",
      tags: ["frontend", "urgent"],
      parent_id: "epic-1",
      workflow_id: "workflow-1",
      current_step_id: "step-1",
      step_name: "in_progress",
    });

    expect(
      taskMatchesFilter(
        task,
        taskFilter({
          levels: ["ticket"],
          tags: ["urgent"],
          children_of: "epic-1",
          search: "cache",
          workflow_id: "workflow-1",
          step_id: "step-1",
          step_names: ["in_progress"],
        })
      )
    ).toBe(true);
    expect(taskMatchesFilter({ ...task, archived: true }, null)).toBe(false);
    for (const mismatch of [
      { levels: ["epic" as const] },
      { tags: ["backend"] },
      { root_only: true },
      { children_of: "other-parent" },
      { search: "missing" },
      { workflow_id: "workflow-2" },
      { step_id: "step-2" },
    ]) {
      expect(taskMatchesFilter(task, taskFilter(mismatch))).toBe(false);
    }
    expect(taskMatchesFilter(task, taskFilter({ step_names: ["review"] }))).toBe(true);
  });

  it("compares taskRunControlsEqual consistently", () => {
    const activeRun = createMockTaskRun({ id: "run-1", task_id: "task-1" });
    const controls = createMockTaskRunControls(activeRun);
    expect(taskRunControlsEqual(null, undefined)).toBe(true);
    expect(taskRunControlsEqual(controls, { ...controls, active_run: { ...activeRun } })).toBe(true);
    expect(taskRunControlsEqual(controls, { ...controls, stoppable: false })).toBe(false);
  });
});
