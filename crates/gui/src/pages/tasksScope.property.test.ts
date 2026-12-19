import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { Task, TaskRunStatus } from "../bindings";
import { activeRunsFromTasks } from "../hooks/useTaskRuns";
import { createMockTask, createMockTaskRun, createMockTaskRunControls } from "../test/test-utils";
import { TASK_SCOPE_CHIPS, deriveScopedTasks, deriveTaskListCounts, type TaskScope } from "./tasksScope";

const ACTIVE: ReadonlySet<TaskRunStatus> = new Set(["queued", "executing", "waiting", "stopping"]);
const TERMINAL: ReadonlySet<TaskRunStatus> = new Set(["stopped", "completed", "failed"]);
const ALL_STATUSES: TaskRunStatus[] = [...ACTIVE, ...TERMINAL];
const HOUR_MS = 60 * 60 * 1000;

const TRANSITIONS: Record<string, { from: (status: TaskRunStatus | null) => boolean; to: TaskRunStatus }> = {
  start: { from: (s) => s === null || TERMINAL.has(s), to: "queued" },
  dispatch: { from: (s) => s === "queued", to: "executing" },
  park: { from: (s) => s === "executing", to: "waiting" },
  resume: { from: (s) => s === "waiting", to: "executing" },
  requestStop: { from: (s) => s === "queued" || s === "executing" || s === "waiting", to: "stopping" },
  acknowledgeStop: { from: (s) => s === "stopping", to: "stopped" },
  complete: { from: (s) => s === "executing", to: "completed" },
  fail: { from: (s) => s !== null && ACTIVE.has(s), to: "failed" },
};

interface TaskSpec {
  run: TaskRunStatus | null;
  blocked: boolean;
  completed: boolean;
  recent: boolean | null;
  parent: number | "dangling" | null;
}

function drawSpec(tc: hegel.TestCase, opts: { withRun?: boolean; parentPoolSize?: number } = {}): TaskSpec {
  const parentKind = opts.parentPoolSize ? tc.draw(gs.integers({ minValue: 0, maxValue: 3 })) : 0;
  return {
    run: opts.withRun && tc.draw(gs.booleans()) ? tc.draw(gs.sampledFrom(ALL_STATUSES)) : null,
    blocked: tc.draw(gs.booleans()),
    completed: tc.draw(gs.booleans()),
    recent: tc.draw(gs.sampledFrom([true, false, null])),
    parent:
      parentKind === 0 || !opts.parentPoolSize
        ? null
        : parentKind === 1
          ? "dangling"
          : tc.draw(gs.integers({ minValue: 0, maxValue: opts.parentPoolSize - 1 })),
  };
}

function toTask(spec: TaskSpec, index: number): Task {
  const id = `t${String(index)}`;
  const updatedAt = spec.recent === null ? null : new Date(Date.now() - (spec.recent ? 1 : 48) * HOUR_MS).toISOString();
  const parentId = spec.parent === null ? null : spec.parent === "dangling" ? "missing-parent" : `t${String(spec.parent)}`;
  const controls =
    spec.run === null
      ? spec.blocked
        ? { runnable: false, stoppable: false, disabled_reason_code: "blocked", disabled_reason: "Blocked", active_run: null }
        : null
      : createMockTaskRunControls(
          createMockTaskRun({ id: `run-${id}`, task_id: id, status: spec.run }),
          spec.blocked ? { disabled_reason_code: "blocked" } : undefined
        );
  return createMockTask({
    id, parent_id: parentId,
    completed_at: spec.completed ? "2026-11-01T00:00:00Z" : null,
    updated_at: updatedAt, run_controls: controls,
  });
}

function expectedCounts(specs: readonly TaskSpec[]) {
  const count = (pred: (s: TaskSpec) => boolean) => specs.filter(pred).length;
  return {
    running: count((s) => s.run === "executing"),
    active: count((s) => s.run !== null && ACTIVE.has(s.run)),
    waiting: count((s) => s.run === "waiting"),
    queued: count((s) => s.run === "queued"),
    blocked: count((s) => s.blocked),
    done: count((s) => s.completed),
    recent: count((s) => s.recent === true),
  };
}

function project(specs: readonly TaskSpec[]) {
  const tasks = specs.map(toTask);
  const counts = deriveTaskListCounts(tasks, activeRunsFromTasks(tasks));
  return { running: counts.running, ...counts.scopes };
}

describe("Tasks page run tallies", () => {
  test("track the reference model through every TaskRun lifecycle move", () => {
    hegel.test((tc) => {
      const size = tc.draw(gs.integers({ minValue: 1, maxValue: 6 }));
      const specs = Array.from({ length: size }, () => drawSpec(tc));
      const steps = tc.draw(gs.integers({ minValue: 0, maxValue: 40 }));
      for (let step = 0; step < steps; step++) {
        const enabled = specs.flatMap((spec, index) =>
          Object.entries(TRANSITIONS).filter(([, m]) => m.from(spec.run)).map(([name, m]) => ({ index, name, to: m.to }))
        );
        const move = tc.draw(gs.sampledFrom(enabled));
        tc.note(`${move.name} t${String(move.index)}`);
        const before = project(specs).running;
        const target = specs.at(move.index);
        if (!target) throw new Error("invalid move index");
        const from = target.run;
        specs[move.index] = { ...target, run: move.to };
        const after = project(specs);
        expect(after).toEqual(expectedCounts(specs));
        expect(after.running).toBeLessThanOrEqual(after.active);
        expect(after.running - before).toBe(Number(move.to === "executing") - Number(from === "executing"));
      }
    }, { testCases: 200 });
  });

  test("agree with the reference counts for snapshots of run statuses and update times", () => {
    hegel.test((tc) => {
      const size = tc.draw(gs.integers({ minValue: 0, maxValue: 8 }));
      const specs = Array.from({ length: size }, () => drawSpec(tc, { withRun: true }));
      expect(project(specs)).toEqual(expectedCounts(specs));
    }, { testCases: 200 });
  });
});

const SCOPES: TaskScope[] = ["all", ...TASK_SCOPE_CHIPS.map((chip) => chip.key)];
const ORACLE_MATCHERS: Record<TaskScope, (spec: TaskSpec) => boolean> = {
  all: () => true,
  active: (s) => s.run !== null && ACTIVE.has(s.run),
  waiting: (s) => s.run === "waiting",
  queued: (s) => s.run === "queued",
  blocked: (s) => s.blocked,
  done: (s) => s.completed,
  recent: (s) => s.recent === true,
};

describe("Tasks page scoped list", () => {
  test("keeps exactly the matches and their ancestors, in input order, even when parent links loop", () => {
    hegel.test((tc) => {
      const size = tc.draw(gs.integers({ minValue: 0, maxValue: 10 }));
      const specs = Array.from({ length: size }, () => drawSpec(tc, { withRun: true, parentPoolSize: size }));
      const scope = tc.draw(gs.sampledFrom(SCOPES));
      const recentOnly = tc.draw(gs.booleans());
      const tasks = specs.map(toTask);
      const actual = deriveScopedTasks(tasks, scope, activeRunsFromTasks(tasks), recentOnly).map((t) => t.id);
      const keep = specs.map((s) => ORACLE_MATCHERS[scope](s) && (!recentOnly || ORACLE_MATCHERS.recent(s)));
      for (let changed = true; changed; ) {
        changed = false;
        specs.forEach(({ parent }, index) => {
          if (keep[index] && typeof parent === "number" && !keep[parent]) {
            keep[parent] = true;
            changed = true;
          }
        });
      }
      expect(actual).toEqual(tasks.filter((_, i) => keep[i]).map((t) => t.id));
    }, { testCases: 300 });
  });
});
