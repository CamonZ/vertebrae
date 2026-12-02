/* ──────────────────────────────────────────────────────────────────
   Workflow Atlas — data bridge.

   buildAtlasModel(summary): PipelineSummary → AtlasModel (pure, geometry-free).
   This is the single source of truth for kind/role derivation, phase columns,
   and edge synthesis. It deliberately drops fake aggregates (runs24h / avg) and
   keeps only the real per-step/-workflow counts: `total` work items parked
   (epic + ticket + task) and `running` (those with an active TaskRun).
   ────────────────────────────────────────────────────────────────── */

import { topologicalColumnSort } from "../../KanbanBoard/columnOrder";
import type {
  JsonValue,
  PipelineStep,
  PipelineSummary,
  PipelineWorkflow,
  StepType,
} from "../../../bindings";
import { hearthStepKind } from "../../WorkflowPipeline/stepTypeStyling";
import {
  routeTransitionLabels,
  transitionSessionLabels,
} from "../inspector/routeSessions";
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

/** Build the globally-unique step ref used as an edge endpoint. */
export function stepRef(workflowId: string, stepId: string): string {
  return `${workflowId}.${stepId}`;
}

/**
 * Derive the visual `Kind` of a step.
 *
 *  Maps the REAL backend `StepType` via `hearthStepKind`, renaming the Hearth
 *  kinds to the Atlas vocabulary: `llm`, `wait`, and `human`. Execute has its
 *  own Atlas kind. Unknown
 *  step types render as a generic `llm` process box.
 */
export function kindFor(step: Pick<PipelineStep, "step_type">): Kind {
  // PipelineStep.step_type is `string | null`. hearthStepKind only recognises
  // the known StepType strings (its lookup table throws on arbitrary values),
  // so gate on the known set and treat anything else as a generic process box.
  const known: ReadonlySet<string> = new Set([
    "llm_inference",
    "structured_inference",
    "execute",
    "route",
    "human_input",
    "wait_children",
    "stop",
    "finish",
  ]);
  const raw = step.step_type;
  if (raw === null || !known.has(raw)) return "llm";
  if (raw === "execute") return "execute";
  const hearth = hearthStepKind(raw as StepType);
  switch (hearth) {
    case "llm":
      return "llm";
    case "structured":
      return "structured";
    case "wait":
      return "wait";
    case "human":
      return "human";
    case "route":
      return "route";
    case "stop":
      return "stop";
    case "finish":
      return "finish";
    case "unknown":
    default:
      return "llm";
  }
}

/** Derive the cosmetic foot `Role` of a step (flow position, not the type). */
export function roleFor(kind: Kind, isFirst: boolean): Role {
  if (isFirst) return "entry";
  if (kind === "route" || kind === "finish") return "exit";
  return "process";
}

/** Column label for a workflow (`kanban_column` or the `UNPHASED` bucket). */
function phaseOf(wf: PipelineWorkflow): string {
  const c = wf.kanban_column;
  return c === null || c.trim() === "" ? UNPHASED : c;
}

/**
 * Order phase columns the way the Board orders its kanban columns: a
 * topological sort over the workflow transitions between columns
 * (`topologicalColumnSort`), so the Map and the Board read left to right alike.
 * The `UNPHASED` bucket is always last.
 */
function orderPhases(
  workflows: PipelineWorkflow[]
): { name: string; members: PipelineWorkflow[] }[] {
  const byPhase = new Map<string, PipelineWorkflow[]>();
  for (const wf of workflows) {
    const p = phaseOf(wf);
    const list = byPhase.get(p);
    if (list) list.push(wf);
    else byPhase.set(p, [wf]);
  }

  const columnOf = new Map<string, string>();
  for (const wf of workflows) {
    if (wf.kanban_column && wf.kanban_column.trim() !== "")
      columnOf.set(wf.id, wf.kanban_column);
  }
  const transitions = workflows.flatMap((wf) => wf.transitions);
  const linked = transitions.some((t) => {
    const from = columnOf.get(t.from_workflow_id);
    const to = columnOf.get(t.to_workflow_id);
    return from !== undefined && to !== undefined && from !== to;
  });
  const rank = new Map(
    topologicalColumnSort(
      new Set(columnOf.values()),
      transitions,
      columnOf
    ).map((name, index) => [name, index])
  );
  const minOrder = (members: PipelineWorkflow[]) =>
    Math.min(...members.map((w) => w.display_order));

  return [...byPhase.entries()]
    .map(([name, members]) => ({
      name,
      members: members
        .slice()
        .sort((a, b) => a.display_order - b.display_order),
    }))
    .sort((a, b) => {
      const au = a.name === UNPHASED;
      const bu = b.name === UNPHASED;
      if (au !== bu) return au ? 1 : -1; // Unphased always last
      // With transitions between columns the Board's order wins; without any
      // there is nothing to sort topologically, so declared order applies.
      if (linked) return (rank.get(a.name) ?? 0) - (rank.get(b.name) ?? 0);
      const d = minOrder(a.members) - minOrder(b.members);
      return d !== 0 ? d : a.name.localeCompare(b.name);
    });
}

/**
 * Resolve a logical step ref for transition tracing. The backend transition is
 * workflow-level and has no source step; graph geometry connects it to the
 * workflow header instead. When a step ref is needed for selection, prefer the
 * last `finish`, then the last `route`, then the last ordered step, falling
 * back to the declared initial step for an empty workflow.
 */
function resolveSourceStep(wf: PipelineWorkflow): string | null {
  const steps = wf.workflow_steps;
  if (steps.length === 0) return wf.initial_step_id;

  const ordered = steps.slice().sort((a, b) => a.step_order - b.step_order);
  const lastFinish = [...ordered]
    .reverse()
    .find((s) => kindFor(s) === "finish");
  if (lastFinish) return lastFinish.id;
  const lastRoute = [...ordered].reverse().find((s) => kindFor(s) === "route");
  if (lastRoute) return lastRoute.id;

  return ordered[ordered.length - 1]?.id ?? wf.initial_step_id;
}

/**
 * Resolve a cross-workflow transition's target step ref. Prefer the declared
 * `target_step_id` (validated against the target workflow's steps), else the
 * target workflow's `initial_step_id`, else its first step.
 */
function resolveTargetStep(
  wf: PipelineWorkflow,
  targetStepId: string | null
): string | null {
  const steps = wf.workflow_steps;
  if (targetStepId !== null && steps.some((s) => s.id === targetStepId)) {
    return targetStepId;
  }
  if (wf.initial_step_id !== null) return wf.initial_step_id;
  const ordered = steps.slice().sort((a, b) => a.step_order - b.step_order);
  return ordered[0]?.id ?? null;
}

/**
 * Pure transform: `PipelineSummary` → `AtlasModel`.
 *
 * Emits:
 *  - `workflows` with derived `phase` + task `total`/`running`.
 *  - `steps` with derived `kind`/`role`.
 *  - `edges`: intra-workflow `loop` edges (from `transitions_to` that point
 *    backward), `branch` edges (a route step's transitions that jump past its
 *    next step) and cross-workflow `handoff` edges (synthesised refs each end).
 *    Next-in-order links are NOT emitted — they are implied by step order.
 *  - `phases`: ordered phase columns.
 *  - `forwardLabels`: route-decision labels (`<rule> · <mode>`) for implied
 *    next-in-order links out of route steps, and session-directive labels
 *    (`<mode>`, or `<mode> · <step>` when it continues another step's
 *    conversation) for those out of other steps. Loop and branch edges carry
 *    theirs in `label`. `routeConfigs` maps route step ids to
 *    their `route_config`; without one a route's edges are unlabeled.
 */
export function buildAtlasModel(
  summary: PipelineSummary,
  routeConfigs: ReadonlyMap<string, JsonValue | null> = new Map()
): AtlasModel {
  const wfById = new Map(summary.workflows.map((w) => [w.id, w]));

  const orderedPhases = orderPhases(summary.workflows);

  const phases: AtlasPhase[] = orderedPhases.map((p, index) => ({
    index,
    name: p.name,
    members: p.members.map((w) => w.id),
  }));

  const workflows: AtlasWorkflow[] = [];
  const steps: AtlasStep[] = [];
  const edges: AtlasEdge[] = [];
  const forwardLabels: Record<string, string> = {};

  for (const wf of summary.workflows) {
    const ordered = wf.workflow_steps
      .slice()
      .sort((a, b) => a.step_order - b.step_order);

    // ── step order index for loop detection (backward transition) ──
    const orderIndex = new Map(ordered.map((s, i) => [s.id, i]));

    let totalSum = 0;
    let runningSum = 0;
    ordered.forEach((s, i) => {
      const kind = kindFor(s);
      const role = roleFor(kind, i === 0);
      // "tasks parked here" = every work item across levels (epic + ticket +
      // task); "running" = how many of those have an active TaskRun.
      const c = s.pipeline_counts;
      const total = c.epic + c.ticket + c.task;
      const running = c.active;
      totalSum += total;
      runningSum += running;
      steps.push({
        id: stepRef(wf.id, s.id),
        stepId: s.id,
        workflowId: wf.id,
        name: s.name,
        stepType: s.step_type,
        kind,
        role,
        order: s.step_order,
        transitionsTo: s.transitions_to,
        transitionSessions: s.transition_sessions ?? {},
        total,
        running,
      });

      // ── intra-workflow loop-backs and route branches ──
      // A transition into an earlier (or same) step in order is a loop. The
      // next-in-order link is implied by step order; a route
      // step's jumps further ahead are emitted as branches so every decision
      // has an edge. Route edges are labelled with their decisions; other
      // edges with their session directive, when they carry one.
      const routeLabels =
        kind === "route"
          ? routeTransitionLabels(routeConfigs.get(s.id))
          : transitionSessionLabels(
              s.transition_sessions,
              (id) =>
                ordered.find((candidate) => candidate.id === id)?.name ?? id
            );
      for (const targetId of s.transitions_to) {
        const fromIdx = i;
        const toIdx = orderIndex.get(targetId);
        if (toIdx === undefined) continue; // target outside this workflow
        const label = routeLabels.get(targetId) ?? null;
        if (toIdx === fromIdx + 1) {
          if (label)
            forwardLabels[
              `${stepRef(wf.id, s.id)}->${stepRef(wf.id, targetId)}`
            ] = label;
          continue;
        }
        if (toIdx > fromIdx && kind !== "route") continue; // implied by order
        edges.push({
          id: `${toIdx > fromIdx ? "B" : "L"}_${wf.id}_${s.id}_${targetId}`,
          kind: toIdx > fromIdx ? "branch" : "loop",
          from: stepRef(wf.id, s.id),
          to: stepRef(wf.id, targetId),
          fromWorkflow: wf.id,
          toWorkflow: wf.id,
          label,
        });
      }
    });

    workflows.push({
      id: wf.id,
      // Empty names are valid backend data; keep the topology legible in every
      // renderer, including the factory overview cards.
      name: wf.name.trim() || "Unnamed workflow",
      description: wf.description,
      initialStepId: wf.initial_step_id,
      phase: phaseOf(wf),
      factoryName: wf.factory_name,
      displayOrder: wf.display_order,
      isDefault: wf.is_default,
      stepIds: ordered.map((s) => s.id),
      total: totalSum,
      running: runningSum,
    });
  }

  // ── cross-workflow handoffs ──
  for (const wf of summary.workflows) {
    for (const t of wf.transitions) {
      const target = wfById.get(t.to_workflow_id);
      if (!target) continue; // dangling target — drop

      const sourceStepId = resolveSourceStep(wf);
      const targetStepId = resolveTargetStep(target, t.target_step_id);
      if (sourceStepId === null || targetStepId === null) continue;

      edges.push({
        id: `X_${t.id}`,
        kind: "cross",
        from: stepRef(wf.id, sourceStepId),
        to: stepRef(target.id, targetStepId),
        fromWorkflow: wf.id,
        toWorkflow: target.id,
        label: t.label === "" ? null : t.label,
      });
    }
  }

  return { workflows, steps, edges, phases, forwardLabels };
}
