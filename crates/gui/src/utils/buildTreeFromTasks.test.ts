import { describe, expect, it } from "vitest";
import { createMockTask } from "../test/test-utils";
import { buildTreeFromTasks } from "./buildTreeFromTasks";

describe("buildTreeFromTasks", () => {
  it("uses server-derived blocked state rather than dependency ids", () => {
    const blocked = createMockTask({
      id: "blocked",
      dependency_ids: [],
      run_controls: {
        runnable: false,
        stoppable: false,
        disabled_reason_code: "blocked",
        disabled_reason: "Task has incomplete blockers",
        active_run: null,
      },
    });
    const doneDeps = createMockTask({
      id: "done-deps",
      dependency_ids: ["finished-blocker"],
      run_controls: {
        runnable: true,
        stoppable: false,
        disabled_reason_code: null,
        disabled_reason: null,
        active_run: null,
      },
    });
    const plain = createMockTask({ id: "plain" });

    const nodes = buildTreeFromTasks([blocked, doneDeps, plain]);
    expect(nodes.find((n) => n.task.id === "blocked")).toMatchObject({ has_blockers: true, blocker_count: 1 });
    expect(nodes.find((n) => n.task.id === "done-deps")).toMatchObject({ has_blockers: false, blocker_count: 0 });
    expect(nodes.find((n) => n.task.id === "plain")).toMatchObject({ has_blockers: false, blocker_count: 0 });
  });

  it("reuses unaffected subtrees and refreshes changed leaves, filters, and reorders", () => {
    const parent = createMockTask({ id: "parent", parent_id: null });
    const a = createMockTask({ id: "a", parent_id: "parent" });
    const b = createMockTask({ id: "b", parent_id: "parent" });
    const other = createMockTask({ id: "other", parent_id: null });
    const cache = new WeakMap();

    const before = buildTreeFromTasks([parent, a, b, other], cache);
    const changed = { ...a, title: "Changed", completed_at: "2026-10-24T00:00:00Z" };
    const after = buildTreeFromTasks([parent, changed, b, other], cache);

    expect(after.at(0)).not.toBe(before.at(0));
    expect(after.at(0)?.children.at(0)?.task).toBe(changed);
    expect(after.at(0)?.children.at(1)).toBe(before.at(0)?.children.at(1));
    expect(after.at(1)).toBe(before.at(1));
    expect(before.at(0)?.children.at(0)?.task).toBe(a);

    expect(buildTreeFromTasks([parent, b, a], cache).at(0)?.children.map((n) => n.task.id)).toEqual(["b", "a"]);
    expect(buildTreeFromTasks([parent, b], cache).at(0)?.children.map((n) => n.task.id)).toEqual(["b"]);
    expect(buildTreeFromTasks([parent, a, b], cache).at(0)?.children.map((n) => n.task.id)).toEqual(["a", "b"]);
  });
});
