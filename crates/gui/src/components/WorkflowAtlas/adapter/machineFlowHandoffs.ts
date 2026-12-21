import type { PipelineSummary, PipelineWorkflow } from "../../../bindings";
import type { PartSpec, RailSpec } from "../../MachineDiagram/flow/spec";
import {
  entryLabels,
  machineId,
  workflowName,
  type Anchor,
  type MachineTransition,
} from "./machineFlowOrder";

export interface HandoffLink {
  readonly from: string;
  readonly fromWorkflow: PipelineWorkflow;
  readonly to: string;
  readonly toWorkflow: PipelineWorkflow;
  readonly targetStep: string;
  readonly ids: string[];
  readonly labels: string[];
}

export interface HandoffContext {
  readonly summary: PipelineSummary;
  readonly context: PipelineSummary | undefined;
  readonly entries: ReadonlySet<string> | undefined;
  readonly workflows: ReadonlyMap<string, PipelineWorkflow>;
  readonly known: ReadonlyMap<string, PipelineWorkflow>;
  readonly parts: PartSpec[];
  readonly rails: RailSpec[];
  readonly diagnostics: string[];
  readonly anchors: Map<string, Anchor>;
  readonly endpoint: (wf: string) => string;
  readonly stub: (direction: "out" | "in", inside: string, outside: PipelineWorkflow) => string;
  readonly target: (wf: PipelineWorkflow, requested: string | null) => { part: string; step: string };
  readonly rail: (id: string, from: string, to: string, metadata: MachineTransition, label?: string) => void;
}

function addLink(
  ctx: HandoffContext,
  links: Map<string, HandoffLink>,
  fromWorkflow: PipelineWorkflow,
  from: string,
  toWorkflow: PipelineWorkflow,
  to: { part: string; step: string },
  transition: PipelineWorkflow["transitions"][number],
): void {
  const key = ctx.entries ? `${from}>${to.part}` : transition.id;
  const entry = links.get(key) ?? {
    from, fromWorkflow, to: to.part, toWorkflow, targetStep: to.step, ids: [], labels: [],
  };
  entry.ids.push(transition.id);
  if (transition.label && !entry.labels.includes(transition.label)) entry.labels.push(transition.label);
  links.set(key, entry);
}

function collectInboundLinks(ctx: HandoffContext, links: Map<string, HandoffLink>): void {
  for (const wf of ctx.context?.workflows ?? []) {
    if (ctx.workflows.has(wf.id)) continue;
    for (const tr of wf.transitions) {
      const toWf = ctx.workflows.get(tr.to_workflow_id);
      if (toWf) addLink(ctx, links, wf, ctx.stub("in", toWf.id, wf), toWf, ctx.target(toWf, tr.target_step_id), tr);
    }
  }
}

function collectLinks(ctx: HandoffContext): Map<string, HandoffLink> {
  const links = new Map<string, HandoffLink>();

  for (const wf of ctx.summary.workflows) {
    for (const tr of wf.transitions) {
      const toWf = ctx.workflows.get(tr.to_workflow_id);
      if (toWf) {
        addLink(ctx, links, wf, ctx.endpoint(wf.id), toWf, ctx.target(toWf, tr.target_step_id), tr);
        continue;
      }
      const outside = ctx.context ? ctx.known.get(tr.to_workflow_id) : undefined;
      if (!outside) {
        ctx.diagnostics.push(`Handoff ${tr.id}: destination workflow outside scope or missing`);
        continue;
      }
      addLink(ctx, links, wf, ctx.endpoint(wf.id), outside, { part: ctx.stub("out", wf.id, outside), step: tr.target_step_id ?? "" }, tr);
    }
  }
  collectInboundLinks(ctx, links);
  return links;
}

function emitEntryMarkers(ctx: HandoffContext): Set<string> {
  const markers = new Set<string>();
  const labels = ctx.entries ? entryLabels(ctx.summary.workflows, ctx.entries) : new Map<string, string>();
  for (const wf of ctx.summary.workflows) {
    const label = labels.get(wf.id);
    if (!label) continue;
    const id = machineId("entry", wf.id);
    markers.add(id);
    ctx.anchors.set(id, { workflow: wf.id, slot: "lead" });
    ctx.parts.push({
      id, kind: "topology endpoint", label,
      job: label === "Starts here" ? `Work enters ${workflowName(wf)} here` : `Spawned child work enters ${workflowName(wf)} here`,
    });
    ctx.rails.push({ id: machineId("entry", wf.id, "rail"), from: `${id}.out`, to: `${ctx.target(wf, null).part}.in` });
  }
  return markers;
}

function emitHandoffRail(ctx: HandoffContext, l: HandoffLink): void {
  const firstId = l.ids[0] ?? "";
  const id = l.ids.length === 1 ? machineId("handoff", firstId) : machineId("handoffs", l.from, l.to);

  ctx.rail(
    id, `${l.from}.out`, `${l.to}.in`,
    {
      kind: "handoff", workflowId: l.fromWorkflow.id, targetWorkflowId: l.toWorkflow.id,
      ...(l.targetStep ? { targetStepId: l.targetStep } : {}),
      transitionId: firstId,
      ...(ctx.entries ? { transitionIds: l.ids, conditions: l.labels } : {}),
    },
    ctx.entries ? undefined : l.labels[0],
  );
}

export function buildHandoffs(ctx: HandoffContext): Set<string> {
  for (const link of collectLinks(ctx).values()) emitHandoffRail(ctx, link);

  return emitEntryMarkers(ctx);
}
