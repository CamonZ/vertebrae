import type { PipelineSummary, PipelineWorkflow } from "../../../bindings";
import { workflowPortFor } from "../../MachineDiagram/flow/parts/workflow";
import type { PartSpec, RailSpec } from "../../MachineDiagram/flow/spec";
import { isWorkflowStepType, WORKFLOW_MAX_STEPS } from "../../MachineDiagram/parts/workflowSpec";
import {
  entryLabels,
  machineId,
  reachable,
  workflowName,
  type Anchor,
  type FlowViewOptions,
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
  readonly flowView: FlowViewOptions | undefined;
  readonly workflows: ReadonlyMap<string, PipelineWorkflow>;
  readonly known: ReadonlyMap<string, PipelineWorkflow>;
  readonly parts: PartSpec[];
  readonly rails: RailSpec[];
  readonly diagnostics: string[];
  readonly anchors: Map<string, Anchor>;
  readonly stubs: Set<string>;
  readonly collapsed: (id: string) => boolean;
  readonly endpoint: (wf: string) => string;
  readonly stub: (direction: "out" | "in", inside: string, outside: PipelineWorkflow, where?: string) => string;
  readonly target: (wf: PipelineWorkflow, requested: string | null) => { part: string; step: string };
  readonly rail: (id: string, from: string, to: string, metadata: MachineTransition, label?: string) => void;
}

function addLink(
  links: Map<string, HandoffLink>,
  flowView: FlowViewOptions | undefined,
  fromWorkflow: PipelineWorkflow,
  from: string,
  toWorkflow: PipelineWorkflow,
  to: { part: string; step: string },
  transition: PipelineWorkflow["transitions"][number],
): void {
  const key = flowView ? `${from}>${to.part}` : transition.id;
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
      if (toWf) addLink(links, ctx.flowView, wf, ctx.stub("in", toWf.id, wf), toWf, ctx.target(toWf, tr.target_step_id), tr);
    }
  }
}

function collectLinks(ctx: HandoffContext): Map<string, HandoffLink> {
  const links = new Map<string, HandoffLink>();
  for (const wf of ctx.summary.workflows) {
    for (const tr of wf.transitions) {
      const toWf = ctx.workflows.get(tr.to_workflow_id);
      if (toWf) {
        addLink(links, ctx.flowView, wf, ctx.endpoint(wf.id), toWf, ctx.target(toWf, tr.target_step_id), tr);
        continue;
      }
      const outside = ctx.context ? ctx.known.get(tr.to_workflow_id) : undefined;
      if (!outside) {
        ctx.diagnostics.push(`Handoff ${tr.id}: destination workflow outside scope or missing`);
        continue;
      }
      addLink(links, ctx.flowView, wf, ctx.endpoint(wf.id), outside, { part: ctx.stub("out", wf.id, outside), step: tr.target_step_id ?? "" }, tr);
    }
  }
  collectInboundLinks(ctx, links);
  return links;
}

function stubFeederLink(ctx: HandoffContext, links: Map<string, HandoffLink>, l: HandoffLink, toWf: PipelineWorkflow): void {
  const found = [...links].find(([, v]) => v === l);
  if (found) links.delete(found[0]);
  const part = ctx.stub("out", l.fromWorkflow.id, toWf, "drawn once on this canvas");
  const nextKey = `${l.from}>${part}`;
  const prior = links.get(nextKey);
  links.set(nextKey, {
    ...l, to: part, ids: [...(prior?.ids ?? []), ...l.ids],
    labels: [...new Set([...(prior?.labels ?? []), ...l.labels])],
  });
}

function collectInternalFeeders(ctx: HandoffContext, links: Map<string, HandoffLink>): Map<string, HandoffLink[]> {
  const feeders = new Map<string, HandoffLink[]>();
  for (const l of links.values()) {
    if (ctx.workflows.has(l.fromWorkflow.id) && l.fromWorkflow.id !== l.toWorkflow.id && ctx.workflows.has(l.toWorkflow.id)) {
      feeders.set(l.toWorkflow.id, [...(feeders.get(l.toWorkflow.id) ?? []), l]);
    }
  }
  return feeders;
}

function stubCrowdedFeeders(
  ctx: HandoffContext,
  links: Map<string, HandoffLink>,
  order: readonly PipelineWorkflow[],
  rank: ReadonlyMap<string, number>,
): void {
  const main = order[0] ? reachable(ctx.summary.workflows, order[0].id) : new Set<string>();
  for (const [to, fed] of collectInternalFeeders(ctx, links)) {
    const toWf = ctx.workflows.get(to);
    if (!toWf || new Set(fed.map((l) => l.fromWorkflow.id)).size < 3) continue;
    const score = (l: HandoffLink) => (main.has(l.fromWorkflow.id) ? order.length : 0) + (rank.get(l.fromWorkflow.id) ?? 0);
    const nearest = fed.reduce((a, b) => (score(b) > score(a) ? b : a));
    for (const l of fed) {
      if (l.fromWorkflow.id !== nearest.fromWorkflow.id) stubFeederLink(ctx, links, l, toWf);
    }
  }
}

function buildStationTargets(ctx: HandoffContext, sortedLinks: readonly HandoffLink[]): Map<string, Map<string, string>> {
  const stationTargets = new Map<string, Map<string, string>>();
  for (const l of sortedLinks) {
    if (!ctx.collapsed(l.fromWorkflow.id) || !ctx.workflows.has(l.fromWorkflow.id)) continue;
    const targets = stationTargets.get(l.fromWorkflow.id) ?? new Map<string, string>();
    if (!targets.has(l.toWorkflow.id)) {
      const taken = new Set(targets.values());
      let label = workflowName(l.toWorkflow);
      for (let n = 2; taken.has(label); n++) label = `${workflowName(l.toWorkflow)} (${String(n)})`;
      targets.set(l.toWorkflow.id, label);
    }
    stationTargets.set(l.fromWorkflow.id, targets);
  }
  return stationTargets;
}

function buildStationParts(
  ctx: HandoffContext,
  stationTargets: ReadonlyMap<string, Map<string, string>>,
): Map<string, { steps: string[]; transitions: string[]; mainLine: boolean }> {
  const stationProps = new Map<string, { steps: string[]; transitions: string[]; mainLine: boolean }>();
  for (const wf of ctx.summary.workflows) {
    if (!ctx.collapsed(wf.id)) continue;
    const id = ctx.endpoint(wf.id);
    const name = workflowName(wf);
    const steps = wf.workflow_steps
      .slice()
      .sort((a, b) => a.step_order - b.step_order)
      .map((s) => (isWorkflowStepType(s.step_type) ? s.step_type : "execute"));
    if (steps.length === 0) {
      ctx.parts.push({ id, kind: "topology endpoint", label: `${name} · no steps`, job: "Workflow without steps" });
      continue;
    }
    if (steps.length > WORKFLOW_MAX_STEPS) {
      ctx.diagnostics.push(`Workflow ${wf.id}: ${String(steps.length)} steps; the station lamps the first ${String(WORKFLOW_MAX_STEPS)}`);
    }
    const props = { steps: steps.slice(0, WORKFLOW_MAX_STEPS), transitions: [...(stationTargets.get(wf.id)?.values() ?? [])], mainLine: true, topology: true };
    stationProps.set(wf.id, props);
    ctx.parts.push({ id, kind: "workflow", label: name, job: `${String(steps.length)} step${steps.length === 1 ? "" : "s"}`, props });
  }
  return stationProps;
}

function emitEntryMarkers(ctx: HandoffContext): Set<string> {
  const markers = new Set<string>();
  const labels = ctx.flowView ? entryLabels(ctx.summary.workflows, ctx.flowView.entries) : new Map<string, string>();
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

function handoffPort(
  ctx: HandoffContext,
  l: HandoffLink,
  stationProps: ReadonlyMap<string, { steps: string[]; transitions: string[]; mainLine: boolean }>,
  stationTargets: ReadonlyMap<string, Map<string, string>>,
): string {
  const station = stationProps.get(l.fromWorkflow.id);
  const targetName = stationTargets.get(l.fromWorkflow.id)?.get(l.toWorkflow.id);
  if (!station || !targetName || l.from !== ctx.endpoint(l.fromWorkflow.id)) return "out";
  return workflowPortFor(station, targetName) ?? "out";
}

function emitHandoffRail(
  ctx: HandoffContext,
  l: HandoffLink,
  stationProps: ReadonlyMap<string, { steps: string[]; transitions: string[]; mainLine: boolean }>,
  stationTargets: ReadonlyMap<string, Map<string, string>>,
): void {
  const port = handoffPort(ctx, l, stationProps, stationTargets);
  const firstId = l.ids[0] ?? "";
  const id = l.ids.length === 1 ? machineId("handoff", firstId) : machineId("handoffs", l.from, l.to);
  ctx.rail(
    id, `${l.from}.${port}`, `${l.to}.in`,
    {
      kind: "handoff", workflowId: l.fromWorkflow.id, targetWorkflowId: l.toWorkflow.id,
      ...(l.targetStep ? { targetStepId: l.targetStep } : {}),
      transitionId: firstId,
      ...(ctx.flowView ? { transitionIds: l.ids, conditions: l.labels } : {}),
    },
    ctx.flowView ? undefined : l.labels[0],
  );
}

export function buildHandoffsAndStations(ctx: HandoffContext, order: readonly PipelineWorkflow[]): Set<string> {
  const links = collectLinks(ctx);
  const rank = new Map(order.map((wf, i) => [wf.id, i]));
  if (ctx.flowView) stubCrowdedFeeders(ctx, links, order, rank);
  const portOrder = (l: HandoffLink): [number, number, number] => [
    Number(ctx.stubs.has(l.to)),
    Number((rank.get(l.toWorkflow.id) ?? 0) <= (rank.get(l.fromWorkflow.id) ?? 0)),
    rank.get(l.toWorkflow.id) ?? 0,
  ];
  const sortedLinks = ctx.flowView
    ? [...links.values()].sort((a, b) => {
        const x = portOrder(a);
        const y = portOrder(b);
        return x[0] - y[0] || x[1] - y[1] || x[2] - y[2];
      })
    : [...links.values()];
  const stationTargets = buildStationTargets(ctx, sortedLinks);
  const stationProps = buildStationParts(ctx, stationTargets);
  for (const l of sortedLinks) emitHandoffRail(ctx, l, stationProps, stationTargets);
  return emitEntryMarkers(ctx);
}
