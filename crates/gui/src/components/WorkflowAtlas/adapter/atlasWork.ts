/**
 * The Atlas's live work: the active TaskRuns sitting on each step part, by
 * their published run status. Pure, so the hook only gathers inputs.
 */
import type { Task, TaskRunStatus } from "../../../bindings";
import type { PartRun, PartWork } from "../../MachineDiagram/flow/partWork";
import type { AtlasMachineFlow } from "./buildMachineFlow";

/** How a run status reads on a step; inactive statuses are not drawn. */
export function runRole(status: TaskRunStatus): PartRun["status"] | null {
  switch (status) {
    case "executing":
    case "stopping":
      return "working";
    case "queued":
      return "queued";
    case "waiting":
      return "waiting";
    case "stopped":
    case "completed":
    case "failed":
      return null;
  }
}

/** Step part ids by step id (steps in a collapsed station have none). */
export function stepParts(
  model: Pick<AtlasMachineFlow, "selections">
): Map<string, string> {
  const parts = new Map<string, string>();
  for (const [partId, sel] of model.selections)
    if (sel.type === "step") parts.set(sel.stepId, partId);
  return parts;
}

export interface AtlasWorkInput {
  /** Tasks with their current step and active run. */
  readonly tasks: readonly Pick<Task, "current_step_id" | "run_controls">[];
  /** Step part ids by step id. */
  readonly parts: ReadonlyMap<string, string>;
  /** When each step execution started (epoch ms), by execution id. */
  readonly enteredAt: ReadonlyMap<string, number>;
  /** Activity instants (epoch ms) of each step execution, by execution id. */
  readonly activity: ReadonlyMap<string, readonly number[]>;
  /** When a run last arrived on each step (epoch ms), by step id. */
  readonly arrivals: ReadonlyMap<string, number>;
  /**
   * Failed runs on each step, by step id. Not reported yet: wire the
   * pipeline summary's per-step failed count here once the backend has it.
   */
  readonly failed?: ReadonlyMap<string, number>;
}

function collectPartRuns(input: AtlasWorkInput): Map<string, PartRun[]> {
  const runs = new Map<string, PartRun[]>();
  for (const task of input.tasks) {
    const run = task.run_controls?.active_run;
    const role = run ? runRole(run.status) : null;
    const partId = task.current_step_id ? input.parts.get(task.current_step_id) : undefined;
    if (!run || !role || !partId) continue;
    const exec = run.latest_step_execution_id;
    const since = exec ? input.enteredAt.get(exec) : undefined;
    const activity = exec ? input.activity.get(exec) : undefined;
    const list = runs.get(partId) ?? [];
    list.push({ status: role, ...(since !== undefined ? { since } : {}), ...(activity !== undefined ? { activity } : {}) });
    runs.set(partId, list);
  }
  return runs;
}

/** Live work by part id; parts with no active run are absent. */
export function atlasWork(input: AtlasWorkInput): Map<string, PartWork> {
  const runs = collectPartRuns(input);
  const work = new Map<string, PartWork>();
  for (const [stepId, partId] of input.parts) {
    const list = runs.get(partId);
    const failed = input.failed?.get(stepId);
    if (!list && !failed) continue;
    const arrivedAt = input.arrivals.get(stepId);
    work.set(partId, {
      runs: list ?? [],
      ...(failed !== undefined ? { failed } : {}),
      ...(arrivedAt !== undefined ? { arrivedAt } : {}),
    });
  }
  return work;
}
