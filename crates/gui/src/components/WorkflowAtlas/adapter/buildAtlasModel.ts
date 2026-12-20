import type { JsonValue, PipelineStep, PipelineSummary, PipelineWorkflow, StepType } from "../../../bindings";
import { topologicalColumnSort } from "../../KanbanBoard/columnOrder";
import { hearthStepKind } from "../../WorkflowPipeline/stepTypeStyling";
import { routeTransitionLabels, transitionSessionLabels } from "../inspector/routeSessions";
import {
  type AtlasEdge,
  type AtlasModel,
  type AtlasPhase,
  type AtlasStep,
  type AtlasWorkflow,
  type Kind,
  type Role,
  UNPHASED,
} from "../layout/types";

export const stepRef = (workflowId: string, stepId: string): string => `${workflowId}.${stepId}`;

const KNOWN_TYPES = new Set([
  "llm_inference", "structured_inference", "execute", "route",
  "human_input", "wait_children", "stop", "finish",
]);

const HEARTH_TO_ATLAS: Record<string, Kind> = {
  llm: "llm", structured: "structured", wait: "wait", human: "human",
  route: "route", stop: "stop", finish: "finish",
};

export function kindFor(step: Pick<PipelineStep, "step_type">): Kind {
  const raw = step.step_type;
  if (raw === null || !KNOWN_TYPES.has(raw)) return "llm";
  if (raw === "execute") return "execute";
  return HEARTH_TO_ATLAS[hearthStepKind(raw as StepType)] ?? "llm";
}

export function roleFor(kind: Kind, isFirst: boolean): Role {
  if (isFirst) return "entry";
  return kind === "route" || kind === "finish" ? "exit" : "process";
}

export function atlasStepOf(workflowId: string, step: PipelineStep, index: number): AtlasStep {
  const kind = kindFor(step);
  const counts = step.pipeline_counts;

  return {
    id: stepRef(workflowId, step.id),
    stepId: step.id,
    workflowId,
    name: step.name,
    stepType: step.step_type,
    kind,
    role: roleFor(kind, index === 0),
    order: step.step_order,
    transitionsTo: step.transitions_to,
    transitionSessions: step.transition_sessions,
    total: counts.epic + counts.ticket + counts.task,
    running: counts.active,
  };
}

const phaseOf = (wf: PipelineWorkflow): string =>
  wf.kanban_column === null || wf.kanban_column.trim() === "" ? UNPHASED : wf.kanban_column;

function orderPhases(workflows: PipelineWorkflow[]): { name: string; members: PipelineWorkflow[] }[] {
  const byPhase = new Map<string, PipelineWorkflow[]>();
  const columnOf = new Map<string, string>();
  for (const wf of workflows) {
    const p = phaseOf(wf);
    byPhase.set(p, [...(byPhase.get(p) ?? []), wf]);
    if (wf.kanban_column && wf.kanban_column.trim() !== "") columnOf.set(wf.id, wf.kanban_column);
  }
  const transitions = workflows.flatMap((wf) => wf.transitions);
  const linked = transitions.some((t) => {
    const f = columnOf.get(t.from_workflow_id);
    const to = columnOf.get(t.to_workflow_id);
    return f !== undefined && to !== undefined && f !== to;
  });
  const rank = new Map(topologicalColumnSort(new Set(columnOf.values()), transitions, columnOf).map((n, i) => [n, i]));
  const minOrder = (m: PipelineWorkflow[]) => Math.min(...m.map((w) => w.display_order));
  return [...byPhase.entries()]
    .map(([name, members]) => ({ name, members: members.slice().sort((a, b) => a.display_order - b.display_order) }))
    .sort((a, b) => {
      if ((a.name === UNPHASED) !== (b.name === UNPHASED)) return a.name === UNPHASED ? 1 : -1;
      if (linked) return (rank.get(a.name) ?? 0) - (rank.get(b.name) ?? 0);
      return minOrder(a.members) - minOrder(b.members) || a.name.localeCompare(b.name);
    });
}

export function resolveSourceStep(wf: PipelineWorkflow): string | null {
  if (wf.workflow_steps.length === 0) return wf.initial_step_id;
  const ordered = wf.workflow_steps.slice().sort((a, b) => a.step_order - b.step_order);
  const rev = [...ordered].reverse();
  return rev.find((s) => kindFor(s) === "finish")?.id ?? rev.find((s) => kindFor(s) === "route")?.id ?? ordered.at(-1)?.id ?? wf.initial_step_id;
}

function resolveTargetStep(wf: PipelineWorkflow, targetStepId: string | null): string | null {
  if (targetStepId !== null && wf.workflow_steps.some((s) => s.id === targetStepId)) return targetStepId;
  if (wf.initial_step_id !== null) return wf.initial_step_id;
  return wf.workflow_steps.slice().sort((a, b) => a.step_order - b.step_order)[0]?.id ?? null;
}

function addIntraEdges(
  wfId: string,
  s: PipelineStep,
  fromIdx: number,
  kind: Kind,
  ordered: readonly PipelineStep[],
  orderIndex: ReadonlyMap<string, number>,
  routeConfigs: ReadonlyMap<string, JsonValue | null>,
  edges: AtlasEdge[],
  forwardLabels: Record<string, string>,
): void {
  const labels =
    kind === "route"
      ? routeTransitionLabels(routeConfigs.get(s.id))
      : transitionSessionLabels(s.transition_sessions, (id) => ordered.find((c) => c.id === id)?.name ?? id);
  for (const targetId of s.transitions_to) {
    const toIdx = orderIndex.get(targetId);
    if (toIdx === undefined) continue;
    const label = labels.get(targetId) ?? null;
    if (toIdx === fromIdx + 1) {
      if (label) forwardLabels[`${stepRef(wfId, s.id)}->${stepRef(wfId, targetId)}`] = label;
      continue;
    }
    if (toIdx > fromIdx && kind !== "route") continue;
    const isBranch = toIdx > fromIdx;
    edges.push({
      id: `${isBranch ? "B" : "L"}_${wfId}_${s.id}_${targetId}`,
      kind: isBranch ? "branch" : "loop",
      from: stepRef(wfId, s.id),
      to: stepRef(wfId, targetId),
      fromWorkflow: wfId,
      toWorkflow: wfId,
      label,
    });
  }
}

export function buildAtlasModel(
  summary: PipelineSummary,
  routeConfigs: ReadonlyMap<string, JsonValue | null> = new Map(),
): AtlasModel {
  const wfById = new Map(summary.workflows.map((w) => [w.id, w]));
  const phases: AtlasPhase[] = orderPhases(summary.workflows).map((p, index) => ({
    index, name: p.name, members: p.members.map((w) => w.id),
  }));
  const workflows: AtlasWorkflow[] = [];
  const steps: AtlasStep[] = [];
  const edges: AtlasEdge[] = [];
  const forwardLabels: Record<string, string> = {};

  for (const wf of summary.workflows) {
    const ordered = wf.workflow_steps.slice().sort((a, b) => a.step_order - b.step_order);
    const orderIndex = new Map(ordered.map((s, i) => [s.id, i]));
    let totalSum = 0;
    let runningSum = 0;
    ordered.forEach((s, i) => {
      const step = atlasStepOf(wf.id, s, i);
      totalSum += step.total;
      runningSum += step.running;
      steps.push(step);
      addIntraEdges(wf.id, s, i, step.kind, ordered, orderIndex, routeConfigs, edges, forwardLabels);
    });
    workflows.push({
      id: wf.id, name: wf.name.trim() || "Unnamed workflow", description: wf.description,
      initialStepId: wf.initial_step_id, phase: phaseOf(wf), factoryName: wf.factory_name,
      displayOrder: wf.display_order, isDefault: wf.is_default, stepIds: ordered.map((s) => s.id),
      total: totalSum, running: runningSum,
    });
  }

  for (const wf of summary.workflows) {
    for (const t of wf.transitions) {
      const target = wfById.get(t.to_workflow_id);
      if (!target) continue;
      const src = resolveSourceStep(wf);
      const dst = resolveTargetStep(target, t.target_step_id);
      if (src !== null && dst !== null) {
        edges.push({
          id: `X_${t.id}`, kind: "cross", from: stepRef(wf.id, src), to: stepRef(target.id, dst),
          fromWorkflow: wf.id, toWorkflow: target.id, label: t.label === "" ? null : t.label,
        });
      }
    }
  }
  return { workflows, steps, edges, phases, forwardLabels };
}
