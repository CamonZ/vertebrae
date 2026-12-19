import { describe, it, expect } from "vitest";
import type { Task } from "../bindings";
import type { TaskTreeNode } from "../types/ui";
import {
  COLLAPSE_THRESHOLD,
  computeVisibleChildren,
  computeVisibleRoots,
  isFullyComplete,
  ROOT_SUMMARY_KEY,
} from "./computeVisibleChildren";

const DONE_AT = "2025-01-02T00:00:00Z";
const BASE_TASK: Task = {
  id: "00000000-0000-0000-0000-000000000000",
  title: "Task",
  description: null,
  level: "task",
  priority: null,
  tags: [],
  workflow_id: null,
  current_step_id: null,
  workflow_name: null,
  step_name: null,
  step_type: null,
  archived: false,
  worktree: null,
  rejection_reason: null,
  parent_id: null,
  dependency_ids: [],
  sections: [],
  refs: [],
  run_controls: null,
  created_at: "2025-01-01T00:00:00Z",
  updated_at: "2025-01-01T00:00:00Z",
  started_at: null,
  completed_at: null,
};

const task = (overrides?: Partial<Task>): Task => ({ ...BASE_TASK, ...overrides });
const node = (t: Task, children: TaskTreeNode[] = []): TaskTreeNode => ({
  task: t,
  has_blockers: false,
  blocker_count: 0,
  children,
});
const doneLeaf = (id: string) => node(task({ id, completed_at: DONE_AT }));
const openLeaf = (id: string) => node(task({ id }));
const opts = (over?: Partial<Parameters<typeof computeVisibleChildren>[1]>) => ({
  hideCompleted: false,
  filtering: false,
  summaryExpanded: new Set<string>(),
  ...over,
});
const childIds = (out: ReturnType<typeof computeVisibleChildren>) =>
  out.map((c) => (c.kind === "node" ? c.node.task.id : c.kind));

describe("isFullyComplete", () => {
  it("handles completed leaves, incomplete leaves, and parent subtrees", () => {
    expect(isFullyComplete(doneLeaf("a"))).toBe(true);
    expect(isFullyComplete(openLeaf("x"))).toBe(false);
    expect(isFullyComplete(node(task({ completed_at: DONE_AT }), [doneLeaf("c1"), doneLeaf("c2")]))).toBe(true);
    expect(isFullyComplete(node(task({ completed_at: DONE_AT }), [openLeaf("c1")]))).toBe(false);
  });

  it("is false when the run finished completed but completed_at is unset", () => {
    const t = task({
      run_controls: {
        runnable: false,
        stoppable: false,
        disabled_reason_code: null,
        disabled_reason: null,
        active_run: {
          id: "r",
          task_id: "t",
          project_id: "p",
          user_id: null,
          status: "completed",
          max_concurrency: null,
          started_at: null,
          ended_at: null,
          stop_requested_at: null,
          latest_step_execution_id: null,
          outcome_kind: null,
          outcome_context: null,
          parent_task_run_id: null,
          root_task_run_id: null,
          triggered_by_step_execution_id: null,
          inserted_at: "2025-01-01T00:00:00Z",
          updated_at: "2025-01-01T00:00:00Z",
        },
      },
    });
    expect(isFullyComplete(node(t))).toBe(false);
  });
});

describe("computeVisibleChildren", () => {
  it("returns children unchanged while filtering", () => {
    const parent = node(task({ id: "p" }), [doneLeaf("a"), doneLeaf("b"), doneLeaf("c"), doneLeaf("d")]);
    const out = computeVisibleChildren(parent, opts({ filtering: true }));
    expect(out).toHaveLength(4);
    expect(out.every((c) => c.kind === "node")).toBe(true);
  });

  it("omits fully-complete children when hideCompleted is on, keeping ones with open work", () => {
    const partlyDone = node(task({ id: "dp", completed_at: DONE_AT }), [openLeaf("gc")]);
    const parent = node(task({ id: "p" }), [openLeaf("open"), doneLeaf("done1"), partlyDone]);
    expect(childIds(computeVisibleChildren(parent, opts({ hideCompleted: true })))).toEqual(["open", "dp"]);
    const allDone = node(task({ id: "p" }), [doneLeaf("d0"), doneLeaf("d1"), doneLeaf("d2")]);
    expect(computeVisibleChildren(allDone, opts({ hideCompleted: true }))).toHaveLength(0);
  });

  it("collapses >= threshold done leaves or fully-complete parents into one summary", () => {
    const leaves = Array.from({ length: COLLAPSE_THRESHOLD }, (_, i) => doneLeaf(`d${String(i)}`));
    const parent = node(task({ id: "p" }), [openLeaf("open"), ...leaves]);
    expect(computeVisibleChildren(parent, opts())).toEqual([
      { kind: "node", node: parent.children[0] },
      { kind: "summary", parentId: "p", count: COLLAPSE_THRESHOLD },
    ]);

    const doneParent = (id: string) => node(task({ id, completed_at: DONE_AT }), [doneLeaf(`${id}-child`)]);
    const epic = node(task({ id: "epic" }), [openLeaf("open"), doneParent("t0"), doneParent("t1"), doneParent("t2")]);
    expect(computeVisibleChildren(epic, opts())).toEqual([
      { kind: "node", node: epic.children[0] },
      { kind: "summary", parentId: "epic", count: 3 },
    ]);
  });

  it("does not collapse fewer than threshold and expands folded leaves when summaryExpanded", () => {
    const small = node(task({ id: "p" }), [doneLeaf("d0"), doneLeaf("d1")]);
    const smallOut = computeVisibleChildren(small, opts());
    expect(smallOut).toHaveLength(2);
    expect(smallOut.every((c) => c.kind === "node")).toBe(true);

    const folded = node(task({ id: "p" }), [doneLeaf("d0"), doneLeaf("d1"), doneLeaf("d2")]);
    const out = computeVisibleChildren(folded, opts({ summaryExpanded: new Set(["p"]) }));
    expect(out[0]).toEqual({ kind: "summary", parentId: "p", count: 3 });
    expect(childIds(out.slice(1))).toEqual(["d0", "d1", "d2"]);
  });
});

describe("computeVisibleRoots", () => {
  it("folds >= threshold roots under ROOT_SUMMARY_KEY, expands inline, and skips below threshold", () => {
    const roots = [openLeaf("open"), doneLeaf("r0"), doneLeaf("r1"), doneLeaf("r2")];
    expect(computeVisibleRoots(roots, opts())).toEqual([
      { kind: "node", node: roots[0] },
      { kind: "summary", parentId: ROOT_SUMMARY_KEY, count: 3 },
    ]);

    const expanded = computeVisibleRoots(roots.slice(1), opts({ summaryExpanded: new Set([ROOT_SUMMARY_KEY]) }));
    expect(expanded[0]).toEqual({ kind: "summary", parentId: ROOT_SUMMARY_KEY, count: 3 });
    expect(childIds(expanded.slice(1))).toEqual(["r0", "r1", "r2"]);

    const few = computeVisibleRoots([doneLeaf("r0"), doneLeaf("r1")], opts());
    expect(few).toHaveLength(2);
    expect(few.every((c) => c.kind === "node")).toBe(true);
  });
});
