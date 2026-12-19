import type { JsonValue, PipelineSummary, PipelineWorkflow } from "../../../bindings";
import { decisionPort } from "../../MachineDiagram/flow/parts/topology";
import type { FlowSpec, PartSpec, RailSpec, RegionSpec } from "../../MachineDiagram/flow/spec";
import { routeDecisions, transitionSessionLabels, type RouteDecision } from "../inspector/routeSessions";
import type { AtlasSelection } from "../inspector/selection";
import type { AtlasStep, AtlasWorkflow, Kind } from "../layout/types";
import { buildAtlasModel } from "./buildAtlasModel";
import { buildHandoffsAndStations, type HandoffContext } from "./machineFlowHandoffs";
import {
  flowViewOrder,
  handoffOrder,
  machineId,
  workflowName,
  type Anchor,
  type AtlasMachineFlow,
  type FlowViewOptions,
  type MachineTransition,
} from "./machineFlowOrder";

export {
  entryLabels,
  factoryEntries,
  handoffOrder,
  machineId,
  type AtlasMachineFlow,
  type FlowViewOptions,
  type MachineTransition,
} from "./machineFlowOrder";

const PART_KIND = {
  llm: "inference step",
  structured: "structured step",
  execute: "execute step",
  route: "route step",
  human: "human gate",
  wait: "wait children",
  stop: "run end",
  finish: "run end",
} as const;

const KNOWN_STEP_TYPES = new Set([
  "llm_inference", "structured_inference", "execute", "route",
  "human_input", "wait_children", "stop", "finish",
]);

interface BuildState extends HandoffContext {
  readonly routeConfigs: ReadonlyMap<string, JsonValue | null>;
  readonly stepOrder: ReadonlyMap<string, number>;
  readonly regions: RegionSpec[];
  readonly selections: Map<string, AtlasSelection>;
  readonly transitions: Map<string, MachineTransition>;
  readonly returns: Set<string>;
  readonly counts: Map<string, { total: number; running: number }>;
  readonly testIds: Map<string, string>;
  readonly destinations: Map<string, string>;
  readonly stations: Set<string>;
  readonly searchNames: Map<string, string>;
  readonly kinds: Map<string, Kind>;
  readonly stepPart: (wf: string, step: string) => string;
}

function disambiguateDecisions(decisions: readonly RouteDecision[], stepId: string, diagnostics: string[]): string[] {
  const freq = new Map<string, number>();
  for (const d of decisions) if (d.key !== "default") freq.set(d.label, (freq.get(d.label) ?? 0) + 1);
  if ([...freq.values()].some((n) => n > 1)) {
    diagnostics.push(`Route ${stepId}: duplicate decision IDs disambiguated by rule position`);
  }
  const used = new Set<string>();
  return decisions.map((d) => {
    if (d.key === "default") return "default";
    let name = (freq.get(d.label) ?? 0) > 1 ? `${d.label} [${d.key}]` : d.label;
    while (used.has(name)) name += ` [${d.key}]`;
    used.add(name);
    return name;
  });
}

function resolveDecisionTarget(
  st: BuildState, wfId: string, stepId: string, d: RouteDecision,
): { toWorkflow: PipelineWorkflow; to: { part: string; step: string } } | null {
  const inScope = st.workflows.get(d.targetWorkflowId ?? wfId);
  const outside = !inScope && d.targetWorkflowId && st.context ? st.known.get(d.targetWorkflowId) : undefined;
  const toWorkflow = inScope ?? outside;
  if (!toWorkflow || (!d.targetStepId && !d.targetWorkflowId)) {
    st.diagnostics.push(`Route ${stepId} decision ${d.label}: unresolved destination`);
    return null;
  }
  if (outside) return { toWorkflow, to: { part: st.stub("out", wfId, outside), step: "" } };
  if (d.targetWorkflowId) return { toWorkflow, to: st.target(toWorkflow, null) };
  const sid = d.targetStepId ?? "";
  if (toWorkflow.workflow_steps.some((s) => s.id === sid)) return { toWorkflow, to: { part: st.stepPart(wfId, sid), step: sid } };
  st.diagnostics.push(`Route ${stepId} decision ${d.label}: dangling step ${sid}`);
  return null;
}

function decisionLabel(d: RouteDecision, toStep: string, steps: readonly AtlasStep[]): string {
  const sid = d.session?.stepId;
  const src = sid && sid !== toStep ? ` · ${steps.find((s) => s.stepId === sid)?.name ?? sid}` : "";
  return `${d.label} · ${d.session?.mode ?? "new"}${src}`;
}

function emitRouteDecisions(
  st: BuildState, wf: AtlasWorkflow, step: AtlasStep, steps: readonly AtlasStep[],
  partId: string, decisions: readonly RouteDecision[], decisionNames: readonly string[],
): Set<string> {
  const linked = new Set<string>();
  for (const [i, d] of decisions.entries()) {
    const resolved = resolveDecisionTarget(st, wf.id, step.stepId, d);
    if (!resolved) continue;
    const { toWorkflow, to } = resolved;
    if (toWorkflow.id === wf.id) linked.add(to.step);
    const dName = decisionNames[i] ?? d.label;
    const isDef = d.key === "default";
    st.rail(
      machineId("decision", wf.id, step.stepId, isDef ? "default" : "rule", dName),
      `${partId}.${isDef ? "default" : decisionPort(dName)}`,
      `${to.part}.in`,
      {
        kind: "decision", workflowId: wf.id, stepId: step.stepId, targetWorkflowId: toWorkflow.id,
        ...(to.step ? { targetStepId: to.step } : {}),
        decisionId: d.label, decisionKey: d.key, session: d.session,
      },
      decisionLabel(d, to.step, steps),
    );
  }
  return linked;
}

function validStepTargets(
  st: BuildState, step: AtlasStep, steps: readonly AtlasStep[], next: AtlasStep | undefined, linked: ReadonlySet<string>,
): string[] {
  const targets = new Set(next ? [...step.transitionsTo, next.stepId] : step.transitionsTo);
  return [...targets].filter((tid) => {
    if (linked.has(tid)) return false;
    if (steps.some((s) => s.stepId === tid)) return true;
    st.diagnostics.push(`Step ${step.stepId}: dangling transition ${tid}`);
    return false;
  });
}

function emitStepTransitions(
  st: BuildState, wf: AtlasWorkflow, step: AtlasStep, steps: readonly AtlasStep[],
  next: AtlasStep | undefined, partId: string, selection: AtlasSelection,
  members: string[], linked: ReadonlySet<string>, names: string[],
): void {
  const validTargets = validStepTargets(st, step, steps, next, linked);
  let outgoing = partId;
  if (step.kind === "finish" && validTargets.length > 0) {
    outgoing = machineId("ordering", wf.id, step.stepId);
    members.push(outgoing);
    st.selections.set(outgoing, selection);
    st.parts.push({ id: outgoing, kind: "topology endpoint", label: `${step.name} · logical ordering`, job: "Ordering/declared links only; finish has no runtime output" });
    st.diagnostics.push(`Finish ${step.stepId}: outgoing links use a logical ordering endpoint`);
  }
  const sessionLabels = transitionSessionLabels(step.transitionSessions, (id) => steps.find((s) => s.stepId === id)?.name ?? id);
  const syntheticName = (label: string) => { let n = label; while (names.includes(n)) n += " (inferred)"; names.push(n); return n; };
  for (const tid of validTargets) {
    const explicit = step.transitionsTo.includes(tid);
    const targetName = steps.find((s) => s.stepId === tid)?.name ?? tid;
    const port = step.kind === "route" ? decisionPort(syntheticName(`${explicit ? "Transition" : "Inferred next"} → ${targetName}`)) : "out";
    st.rail(
      machineId("transition", wf.id, step.stepId, tid), `${outgoing}.${port}`, `${st.stepPart(wf.id, tid)}.in`,
      { kind: explicit ? "explicit" : "inferred", workflowId: wf.id, stepId: step.stepId, targetWorkflowId: wf.id, targetStepId: tid },
      step.kind === "route" ? undefined : sessionLabels.get(tid),
    );
  }
}

function buildExpandedStep(
  st: BuildState,
  wf: AtlasWorkflow,
  step: AtlasStep,
  steps: readonly AtlasStep[],
  next: AtlasStep | undefined,
  members: string[],
): void {
  const partId = st.stepPart(wf.id, step.stepId);
  const selection: AtlasSelection = { type: "step", workflowId: wf.id, stepId: step.stepId };
  st.selections.set(partId, selection);
  st.counts.set(partId, { total: step.total, running: step.running });
  st.testIds.set(partId, `step-node-${step.name}`);
  members.push(partId);
  const decisions = step.kind === "route" ? routeDecisions(st.routeConfigs.get(step.stepId)) : [];
  if (step.kind === "route" && decisions.length === 0) {
    st.diagnostics.push(`Route ${step.stepId}: unknown/empty config; only summary transitions and inferred order are shown`);
  }
  if (!step.stepType || !KNOWN_STEP_TYPES.has(step.stepType)) {
    st.diagnostics.push(`Step ${step.stepId}: unknown type ${step.stepType ?? "null"}; neutral process fallback`);
  }
  const decisionNames = disambiguateDecisions(decisions, step.stepId, st.diagnostics);
  const names = decisionNames.filter((_, i) => decisions[i]?.key !== "default");
  const linked = emitRouteDecisions(st, wf, step, steps, partId, decisions, decisionNames);
  emitStepTransitions(st, wf, step, steps, next, partId, selection, members, linked, names);
  st.kinds.set(partId, step.kind);
  st.searchNames.set(partId, step.name);
  st.parts.push({
    id: partId,
    kind: PART_KIND[step.kind],
    label: step.name,
    props: {
      topology: true,
      ...(step.kind === "route" ? { decisions: names, defaultDecision: decisions.some((d) => d.key === "default") } : {}),
      ...(step.kind === "stop" || step.kind === "finish" ? { form: step.kind } : {}),
    },
  });
}

function createBuildState(
  summary: PipelineSummary,
  routeConfigs: ReadonlyMap<string, JsonValue | null>,
  context: PipelineSummary | undefined,
  flowView: FlowViewOptions | undefined,
  stepOrder: Map<string, number>,
): BuildState {
  const parts: PartSpec[] = [];
  const rails: RailSpec[] = [];
  const regions: RegionSpec[] = [];
  const selections = new Map<string, AtlasSelection>();
  const transitions = new Map<string, MachineTransition>();
  const returns = new Set<string>();
  const counts = new Map<string, { total: number; running: number }>();
  const testIds = new Map<string, string>();
  const diagnostics: string[] = [];
  const destinations = new Map<string, string>();
  const stations = new Set<string>();
  const searchNames = new Map<string, string>();
  const kinds = new Map<string, Kind>();
  const workflows = new Map(summary.workflows.map((wf) => [wf.id, wf]));
  const known = new Map((context ?? summary).workflows.map((wf) => [wf.id, wf]));
  const anchors = new Map<string, Anchor>();
  const stubs = new Set<string>();
  const collapsed = (id: string) => Boolean(flowView && !flowView.expanded.has(id));
  const endpoint = (wf: string) => machineId("workflow", wf);
  const stepPart = (wf: string, step: string) => machineId("step", wf, step);

  const stub = (direction: "out" | "in", inside: string, outside: PipelineWorkflow, where = "outside this view") => {
    const id = machineId("stub", direction, inside, outside.id);
    if (!stubs.has(id)) {
      stubs.add(id);
      anchors.set(id, { workflow: inside, slot: direction === "in" ? "lead" : "trail" });
      destinations.set(id, outside.id);
      searchNames.set(id, outside.name);
      parts.push({
        id, kind: "topology endpoint", scale: 0.5,
        label: direction === "out" ? `→ ${outside.name}` : `${outside.name} →`,
        job: direction === "out" ? `Handoff to ${outside.name}, ${where}` : `Handoff from ${outside.name}, ${where}`,
      });
    }
    return id;
  };

  const destination = (wf: PipelineWorkflow, requested: string | null): string => {
    if (requested && wf.workflow_steps.some((s) => s.id === requested)) return requested;
    if (requested) diagnostics.push(`Workflow ${wf.id}: missing target ${requested}; using initial/first/logical endpoint`);
    if (wf.initial_step_id && wf.workflow_steps.some((s) => s.id === wf.initial_step_id)) return wf.initial_step_id;
    if (wf.initial_step_id) diagnostics.push(`Workflow ${wf.id}: missing initial step ${wf.initial_step_id}`);
    return wf.workflow_steps.slice().sort((a, b) => a.step_order - b.step_order)[0]?.id ?? "";
  };

  const target = (wf: PipelineWorkflow, requested: string | null) => {
    if (collapsed(wf.id)) return { part: endpoint(wf.id), step: "" };
    const step = destination(wf, requested);
    return { part: step ? stepPart(wf.id, step) : endpoint(wf.id), step };
  };

  const isBackRail = (m: MachineTransition): boolean => {
    if (m.targetWorkflowId !== m.workflowId || !m.stepId || !m.targetStepId) return false;
    const fromOrd = stepOrder.get(m.stepId);
    const toOrd = stepOrder.get(m.targetStepId);
    return fromOrd !== undefined && toOrd !== undefined && toOrd <= fromOrd;
  };

  const rail = (id: string, from: string, to: string, metadata: MachineTransition, label?: string) => {
    const back = isBackRail(metadata);
    if (back) returns.add(id);
    const quiet = Boolean(label && back);
    rails.push({ id, from, to, ...(label && !quiet ? { label } : {}), conditional: metadata.kind === "decision" });
    transitions.set(id, quiet && label ? { ...metadata, conditions: [label] } : metadata);
  };

  return {
    summary, context, flowView, routeConfigs, stepOrder, workflows, known, parts, rails, regions,
    selections, transitions, returns, counts, testIds, diagnostics, destinations, stations,
    searchNames, kinds, anchors, stubs, collapsed, endpoint, stepPart, stub, target, rail,
  };
}

function buildWorkflowEntry(st: BuildState, wf: AtlasWorkflow, steps: readonly AtlasStep[]): void {
  const id = st.endpoint(wf.id);
  st.anchors.set(id, { workflow: wf.id, slot: "own" });
  if (st.collapsed(wf.id)) {
    st.destinations.set(id, wf.id);
    st.stations.add(id);
    st.searchNames.set(id, workflowName(wf));
    st.counts.set(id, { total: wf.total, running: wf.running });
    st.testIds.set(id, `workflow-station-${workflowName(wf)}`);
    return;
  }
  st.selections.set(id, { type: "workflow", workflowId: wf.id });
  st.selections.set(machineId("region", wf.id), { type: "workflow", workflowId: wf.id });
  st.counts.set(id, { total: wf.total, running: wf.running });
  const handsOff = st.workflows.get(wf.id)?.transitions.some((t) => st.workflows.has(t.to_workflow_id) || (Boolean(st.context) && st.known.has(t.to_workflow_id))) ?? false;
  st.parts.push({ id, kind: "topology endpoint", label: handsOff ? "handoffs" : "no handoffs", job: "Logical workflow handoff endpoint; runtime source step unknown", scale: 0.5 });
  const members = [id];
  for (const [index, step] of steps.entries()) buildExpandedStep(st, wf, step, steps, steps[index + 1], members);
  for (const member of members) st.anchors.set(member, { workflow: wf.id, slot: "own" });
  st.regions.push({ id: machineId("region", wf.id), label: wf.name, liveHeader: true, parts: members });
}

export function buildMachineFlow(
  summary: PipelineSummary,
  routeConfigs: ReadonlyMap<string, JsonValue | null> = new Map(),
  scope = "",
  context?: PipelineSummary,
  flowView?: FlowViewOptions,
): AtlasMachineFlow {
  const model = buildAtlasModel(summary, routeConfigs);
  const st = createBuildState(summary, routeConfigs, context, flowView, new Map(model.steps.map((s, i) => [s.stepId, i])));
  for (const wf of model.workflows) buildWorkflowEntry(st, wf, model.steps.filter((s) => s.workflowId === wf.id));

  const order = flowView ? handoffOrder(summary.workflows, flowView.entries) : [];
  const markers = buildHandoffsAndStations(st, order);
  const isInbound = (p: PartSpec) => st.destinations.has(p.id) && p.id.startsWith(machineId("stub", "in"));
  const ordered = flowView ? flowViewOrder(st.parts, st.anchors, order) : [...st.parts.filter(isInbound), ...st.parts.filter((p) => !isInbound(p))];

  const spec: FlowSpec = {
    version: 1,
    parts: ordered.map((p) =>
      st.kinds.has(p.id)
        ? { ...p, labels: { title: "shown", subtitle: "hover" } }
        : p.kind === "workflow" || markers.has(p.id)
          ? { ...p, labels: { title: "shown", subtitle: "hidden" } }
          : p,
    ),
    rails: st.rails,
    regions: st.regions,
  };
  return {
    spec, structuralKey: JSON.stringify({ scope, spec }), selections: st.selections, transitions: st.transitions,
    counts: st.counts, testIds: st.testIds, diagnostics: st.diagnostics, destinations: st.destinations,
    stations: st.stations, names: st.searchNames, kinds: st.kinds, returns: st.returns,
  };
}
