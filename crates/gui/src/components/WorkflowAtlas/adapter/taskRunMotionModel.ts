import {
  events,
  type PipelineSummary,
  type TaskRunStepChangedEvent,
} from "../../../bindings";
import type { DiagramPart } from "../../MachineDiagram/flow/compile";
import { apply, partTurn } from "../../MachineDiagram/orientation";
import type { Point } from "../../MachineDiagram/route";
import type { AtlasMachineFlow } from "./buildMachineFlow";

export const TRAVEL_MS = 900;
export const ARRIVE_MS = 700;
export const MAX_TRAVELLING = 6;

export type MoveSource = (
  onMove: (
    move: Pick<TaskRunStepChangedEvent, "from_step_id" | "to_step_id" | "task_run_id">,
  ) => void,
) => () => void;

export const taskRunMoves: MoveSource = (onMove) => {
  let stop: (() => void) | null = null;
  let cancelled = false;
  void events.taskRunStepChangedEvent
    .listen((event) => { onMove(event.payload); })
    .then((unlisten) => {
      if (cancelled) unlisten();
      else stop = unlisten;
    })
    .catch(() => undefined);
  return () => {
    cancelled = true;
    stop?.();
  };
};

function matchTransitionRail(
  t: AtlasMachineFlow["transitions"] extends ReadonlyMap<string, infer T> ? T : never,
  fromWfId: string,
  toWfId: string,
  fromStepId: string,
  toStepId: string,
): "exact" | "handoff" | null {
  if (t.workflowId !== fromWfId || t.targetWorkflowId !== toWfId) return null;
  if (t.stepId === fromStepId && t.targetStepId === toStepId) return "exact";
  if (fromWfId !== toWfId && t.kind === "handoff") return t.targetStepId === toStepId ? "exact" : "handoff";
  return null;
}

export function railForMove(
  summary: PipelineSummary,
  model: Pick<AtlasMachineFlow, "transitions">,
  fromStepId: string | null,
  toStepId: string | null,
): string | null {
  if (!fromStepId || !toStepId) return null;
  const wfOf = (id: string) => summary.workflows.find((wf) => wf.workflow_steps.some((s) => s.id === id));
  const from = wfOf(fromStepId);
  const to = wfOf(toStepId);
  if (!from || !to) return null;
  let fallback: string | null = null;
  for (const [id, t] of model.transitions) {
    const match = matchTransitionRail(t, from.id, to.id, fromStepId, toStepId);
    if (match === "exact") return id;
    if (match === "handoff") fallback ??= id;
  }
  return fallback;
}

export function partCenter(part: DiagramPart): Point {
  const [left, top, width, height] = part.bb;
  const centre: Point = [(left + width / 2) * part.scale, (top + height / 2) * part.scale];
  const [x, y] = apply(partTurn(part.direction ?? "right", part.scale), centre);

  return [part.position.x + x, part.position.y + y];
}

export function along(points: readonly Point[], f: number): Point {
  const first = points.at(0);
  if (!first) return [0, 0];
  const lengths = points.slice(1).map((p, i) => {
    const prev = points.at(i) ?? first;
    return Math.hypot(p[0] - prev[0], p[1] - prev[1]);
  });
  let left = Math.max(0, Math.min(1, f)) * lengths.reduce((a, b) => a + b, 0);
  for (let i = 0; i < lengths.length; i++) {
    const seg = lengths.at(i) ?? 0;
    const p0 = points.at(i);
    const p1 = points.at(i + 1);
    if (left <= seg && seg > 0 && p0 && p1) {
      const t = left / seg;
      return [p0[0] + (p1[0] - p0[0]) * t, p0[1] + (p1[1] - p0[1]) * t];
    }
    left -= seg;
  }
  return points.at(-1) ?? first;
}
