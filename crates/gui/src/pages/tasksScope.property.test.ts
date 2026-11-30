/**
 * Tasks-page scope model checked against references written from the TaskRun
 * contract (Sacrum `TaskRuns.Status`), not from the implementation:
 *
 * - active   = queued | executing | waiting | stopping
 * - running  = executing (the only status the UI labels "Running")
 * - stoppable = queued | executing | waiting; stopping ends in stopped
 *
 * Sacrum presents `run_controls.active_run` only for active runs, so on this
 * page a task is done exactly when it carries `completed_at`.
 */
import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { Task, TaskRunStatus } from "../bindings";
import { activeRunsFromTasks } from "../hooks/useTaskRuns";
import {
  createMockTask,
  createMockTaskRun,
  createMockTaskRunControls,
} from "../test/test-utils";
import {
  TASK_SCOPE_CHIPS,
  deriveScopedTasks,
  deriveTaskListCounts,
  type TaskScope,
} from "./tasksScope";

const ACTIVE: ReadonlySet<TaskRunStatus> = new Set([
  "queued",
  "executing",
  "waiting",
  "stopping",
]);
const TERMINAL: ReadonlySet<TaskRunStatus> = new Set([
  "stopped",
  "completed",
  "failed",
]);
const ALL_STATUSES: TaskRunStatus[] = [...ACTIVE, ...TERMINAL];

/** Legal TaskRun lifecycle moves; `start` opens a fresh run on an idle task. */
const TRANSITIONS: Record<
  string,
  { from: (status: TaskRunStatus | null) => boolean; to: TaskRunStatus }
> = {
  start: { from: (s) => s === null || TERMINAL.has(s), to: "queued" },
  dispatch: { from: (s) => s === "queued", to: "executing" },
  park: { from: (s) => s === "executing", to: "waiting" },
  resume: { from: (s) => s === "waiting", to: "executing" },
  requestStop: {
    from: (s) => s === "queued" || s === "executing" || s === "waiting",
    to: "stopping",
  },
  acknowledgeStop: { from: (s) => s === "stopping", to: "stopped" },
  complete: { from: (s) => s === "executing", to: "completed" },
  fail: { from: (s) => s !== null && ACTIVE.has(s), to: "failed" },
};

const HOUR_MS = 60 * 60 * 1000;

interface TaskSpec {
  run: TaskRunStatus | null;
  blocked: boolean;
  completed: boolean;
  recent: boolean | null;
  parent: number | "dangling" | null;
}

function toTask(spec: TaskSpec, index: number): Task {
  const id = `t${index}`;
  const updatedAt =
    spec.recent === null
      ? null
      : new Date(Date.now() - (spec.recent ? 1 : 48) * HOUR_MS).toISOString();
  const parentId =
    spec.parent === null
      ? null
      : spec.parent === "dangling"
        ? "missing-parent"
        : `t${spec.parent}`;
  const controls =
    spec.run === null
      ? spec.blocked
        ? {
            runnable: false,
            stoppable: false,
            disabled_reason_code: "blocked",
            disabled_reason: "Blocked",
            active_run: null,
          }
        : null
      : createMockTaskRunControls(
          createMockTaskRun({ id: `run-${id}`, task_id: id, status: spec.run }),
          spec.blocked ? { disabled_reason_code: "blocked" } : undefined
        );

  return createMockTask({
    id,
    parent_id: parentId,
    completed_at: spec.completed ? "2026-11-01T00:00:00Z" : null,
    updated_at: updatedAt,
    run_controls: controls,
  });
}

function expectedCounts(specs: readonly TaskSpec[]) {
  const count = (pred: (spec: TaskSpec) => boolean) =>
    specs.filter(pred).length;
  const isActive = (spec: TaskSpec) => spec.run !== null && ACTIVE.has(spec.run);

  return {
    running: count((s) => s.run === "executing"),
    active: count(isActive),
    waiting: count((s) => s.run === "waiting"),
    queued: count((s) => s.run === "queued"),
    blocked: count((s) => s.blocked),
    done: count((s) => s.completed),
  };
}

function project(specs: readonly TaskSpec[]) {
  const tasks = specs.map(toTask);
  const counts = deriveTaskListCounts(tasks, activeRunsFromTasks(tasks));
  return {
    running: counts.running,
    active: counts.scopes.active,
    waiting: counts.scopes.waiting,
    queued: counts.scopes.queued,
    blocked: counts.scopes.blocked,
    done: counts.scopes.done,
  };
}

describe("Tasks page run tallies", () => {
  test("track the reference model through every TaskRun lifecycle move", () =>
    hegel.test(
      (tc) => {
        const size = tc.draw(gs.integers({ minValue: 1, maxValue: 6 }));
        const specs: TaskSpec[] = Array.from({ length: size }, () => ({
          run: null,
          blocked: tc.draw(gs.booleans()),
          completed: tc.draw(gs.booleans()),
          recent: null,
          parent: null,
        }));
        const steps = tc.draw(gs.integers({ minValue: 0, maxValue: 40 }));

        for (let step = 0; step < steps; step++) {
          const enabled = specs.flatMap((spec, index) =>
            Object.entries(TRANSITIONS)
              .filter(([, move]) => move.from(spec.run))
              .map(([name, move]) => ({ index, name, to: move.to }))
          );
          const move = tc.draw(gs.sampledFrom(enabled));
          tc.note(`${move.name} t${move.index}`);

          const before = project(specs).running;
          const from = specs[move.index].run;
          specs[move.index] = { ...specs[move.index], run: move.to };
          const after = project(specs);

          expect(after).toEqual(expectedCounts(specs));
          expect(after.running).toBeLessThanOrEqual(after.active);
          expect(after.running - before).toBe(
            Number(move.to === "executing") - Number(from === "executing")
          );
        }
      },
      { testCases: 200 }
    ));

  test("agree with the reference counts for any snapshot of run statuses", () =>
    hegel.test(
      (tc) => {
        const size = tc.draw(gs.integers({ minValue: 0, maxValue: 8 }));
        const specs: TaskSpec[] = Array.from({ length: size }, () => ({
          run: tc.draw(gs.booleans()) ? tc.draw(gs.sampledFrom(ALL_STATUSES)) : null,
          blocked: tc.draw(gs.booleans()),
          completed: tc.draw(gs.booleans()),
          recent: null,
          parent: null,
        }));

        expect(project(specs)).toEqual(expectedCounts(specs));
      },
      { testCases: 200 }
    ));
});

const SCOPES: TaskScope[] = ["all", ...TASK_SCOPE_CHIPS.map((chip) => chip.key)];

/** Contract predicate per scope, independent of `matchesScope`. */
function oracleMatches(spec: TaskSpec, scope: TaskScope): boolean {
  switch (scope) {
    case "all":
      return true;
    case "active":
      return spec.run !== null && ACTIVE.has(spec.run);
    case "waiting":
    case "queued":
      return spec.run === scope;
    case "blocked":
      return spec.blocked;
    case "done":
      return spec.completed;
    case "recent":
      return spec.recent === true;
  }
}

describe("Tasks page scoped list", () => {
  test("keeps exactly the matches and their ancestors, in input order, even when parent links loop", () =>
    hegel.test(
      (tc) => {
        const size = tc.draw(gs.integers({ minValue: 0, maxValue: 10 }));
        const specs: TaskSpec[] = [];
        for (let index = 0; index < size; index++) {
          const parentKind = tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));
          specs.push({
            run: tc.draw(gs.booleans())
              ? tc.draw(gs.sampledFrom(ALL_STATUSES))
              : null,
            blocked: tc.draw(gs.booleans()),
            completed: tc.draw(gs.booleans()),
            recent: tc.draw(gs.sampledFrom([true, false, null])),
            // Any index may be a parent, so self-parents and longer loops occur.
            parent:
              parentKind === 0
                ? null
                : parentKind === 1
                  ? "dangling"
                  : tc.draw(gs.integers({ minValue: 0, maxValue: size - 1 })),
          });
        }
        const scope = tc.draw(gs.sampledFrom(SCOPES));
        const recentOnly = tc.draw(gs.booleans());

        const tasks = specs.map(toTask);
        const actual = deriveScopedTasks(
          tasks,
          scope,
          activeRunsFromTasks(tasks),
          recentOnly
        ).map((task) => task.id);

        // A task stays when it matches or is reachable from a match through
        // parent links: the least fixpoint of "kept tasks keep their parent".
        const keep = specs.map(
          (spec) =>
            oracleMatches(spec, scope) &&
            (!recentOnly || oracleMatches(spec, "recent"))
        );
        for (let changed = true; changed; ) {
          changed = false;
          specs.forEach(({ parent }, index) => {
            if (keep[index] && typeof parent === "number" && !keep[parent]) {
              keep[parent] = true;
              changed = true;
            }
          });
        }
        const expected = tasks
          .filter((_, index) => keep[index])
          .map((task) => task.id);

        expect(actual).toEqual(expected);
      },
      { testCases: 300 }
    ));
});
