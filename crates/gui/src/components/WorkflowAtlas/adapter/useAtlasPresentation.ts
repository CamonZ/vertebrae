import { useState } from "react";
import { isWorkflowEntity } from "../../../stores/panels";
import { useSelectedProjectEntitySelection } from "../../../stores/uiSelectors";
import { useUIStore } from "../../../stores/uiStore";
import type { DiagramTimeline } from "../../MachineDiagram/flow/compile";
import type { FlowPresentation } from "../../MachineDiagram/flow/presentation";
import type { DiagramInteraction } from "../../MachineDiagram/interaction";
import type { AtlasMachineFlow } from "./buildMachineFlow";

export interface AtlasConnection {
  readonly id: string;
  readonly direction: "in" | "out";
  readonly workflow: string;
  readonly step?: string;
  readonly label?: string;
  readonly handoff: boolean;
}

export interface AtlasTrace {
  readonly title: string;
  readonly kind: "workflow" | "step" | "rail";
  readonly connections: readonly AtlasConnection[];
}

function findSelectedParts(
  model: AtlasMachineFlow,
  selection: ReturnType<typeof useSelectedProjectEntitySelection>,
): Set<string> {
  const selected = new Set<string>();
  if (!isWorkflowEntity(selection)) return selected;
  for (const [id, entity] of model.selections) {
    const sameStep = entity.type !== "step" || (selection.type === "step" && entity.stepId === selection.stepId);
    if (entity.type === selection.type && entity.workflowId === selection.workflowId && sameStep) selected.add(id);
  }
  return selected;
}

function matchesInspectorEdge(model: AtlasMachineFlow, railId: string, edge: string): boolean {
  if (edge === railId) return true;
  const m = model.transitions.get(railId);
  if (!m) return false;
  const ids = m.transitionIds ?? (m.transitionId ? [m.transitionId] : []);
  if (ids.some((id) => edge === id || edge === `X_${id}`)) return true;
  if (!m.stepId || !m.targetStepId) return false;
  return edge === `B_${m.workflowId}_${m.stepId}_${m.targetStepId}` || edge === `L_${m.workflowId}_${m.stepId}_${m.targetStepId}`;
}

function findInspectorRails(
  model: AtlasMachineFlow, diagram: DiagramTimeline | undefined, pointedRail: string | null, edge: string | null,
): Set<string> {
  if (pointedRail) return new Set([pointedRail]);
  if (!edge) return new Set();
  const result = new Set<string>();
  for (const rail of diagram?.rails ?? []) if (matchesInspectorEdge(model, rail.id, edge)) result.add(rail.id);
  return result;
}

function foldRegionCountsAndRoots(
  model: AtlasMachineFlow, diagram: DiagramTimeline | undefined, roots: ReadonlySet<string>, traced: Set<string>,
): Map<string, { total: number; running: number }> {
  const counts = new Map(model.counts);
  for (const g of diagram?.regions ?? []) {
    if (roots.has(g.id)) for (const id of g.parts) traced.add(id);
    if (model.selections.get(g.id)?.type !== "workflow") continue;
    const ep = g.parts.find((id) => model.selections.get(id)?.type === "workflow");
    if (!ep) continue;
    const epCount = counts.get(ep);
    if (epCount) counts.set(g.id, epCount);
    counts.delete(ep);
  }
  return counts;
}

function resolveRailFlow(
  diagramRails: DiagramTimeline["rails"],
  rails: Set<string>,
  own: ReadonlySet<string>,
  pointedRail: string | null,
  isRegionTrace: boolean,
): Map<string, "in" | "out"> {
  const flow = new Map<string, "in" | "out">();
  if (pointedRail) return flow;
  for (const r of diagramRails) {
    if (!rails.has(r.id)) continue;
    const from = own.has(r.from.part);
    const to = own.has(r.to.part);
    if (from !== to) flow.set(r.id, from ? "out" : "in");
    else if (isRegionTrace) rails.delete(r.id);
  }
  return flow;
}

function expandTracedNeighbours(diagram: DiagramTimeline | undefined, rails: ReadonlySet<string>, traced: Set<string>): void {
  for (const r of diagram?.rails ?? []) if (rails.has(r.id)) { traced.add(r.from.part); traced.add(r.to.part); }
  for (const g of diagram?.regions ?? []) if (g.parts.some((id) => traced.has(id))) traced.add(g.id);
}

function computeTraceGraph(
  model: AtlasMachineFlow, diagram: DiagramTimeline | undefined,
  roots: ReadonlySet<string>, trace: string | null, pointedRail: string | null, inspectorRails: ReadonlySet<string>,
) {
  const traced = new Set(roots);
  const counts = foldRegionCountsAndRoots(model, diagram, roots, traced);
  const diagramRails = diagram?.rails ?? [];
  const hasInspector = inspectorRails.size > 0;
  const rails = new Set(
    diagramRails
      .filter((r) => (hasInspector ? inspectorRails.has(r.id) : traced.has(r.from.part) || traced.has(r.to.part)))
      .map((r) => r.id),
  );
  const isRegionTrace = !hasInspector && Boolean(trace && diagram?.regions.some((g) => g.id === trace));
  const flow = resolveRailFlow(diagramRails, rails, new Set(traced), pointedRail, isRegionTrace);
  expandTracedNeighbours(diagram, rails, traced);
  return { traced, counts, rails, flow };
}

function collectQueryMatches(model: AtlasMachineFlow, q: string): Set<string> {
  const matches = new Set<string>();
  for (const region of model.spec.regions ?? []) {
    if (region.label?.toLocaleLowerCase().includes(q)) {
      matches.add(region.id);
      for (const id of region.parts) matches.add(id);
    }
  }
  for (const [id, name] of model.names) if (name.toLocaleLowerCase().includes(q)) matches.add(id);
  return matches;
}

function computeDimmed(model: AtlasMachineFlow, diagram: DiagramTimeline | undefined, query: string, active: boolean): Set<string> {
  const q = query.trim().toLocaleLowerCase();
  if (!q || active) return new Set();
  const matches = collectQueryMatches(model, q);
  const dimmed = new Set<string>();
  for (const id of [...model.selections.keys(), ...model.spec.parts.map((p) => p.id)]) if (!matches.has(id)) dimmed.add(id);
  for (const r of diagram?.rails ?? []) if (!matches.has(r.from.part) || !matches.has(r.to.part)) dimmed.add(r.id);
  return dimmed;
}

function buildNameLookup(model: AtlasMachineFlow) {
  const regionName = new Map<string, string>();
  for (const r of model.spec.regions ?? []) {
    const e = model.selections.get(r.id);
    if (e?.type === "workflow") regionName.set(e.workflowId, r.label ?? e.workflowId);
  }
  const partName = new Map(model.spec.parts.map((p) => [p.id, p.label]));
  const workflowOf = (part: string) => {
    const e = model.selections.get(part);
    return (e ? regionName.get(e.workflowId) : undefined) ?? model.names.get(part) ?? partName.get(part) ?? "";
  };
  const stepOf = (part: string) => (model.selections.get(part)?.type === "step" ? partName.get(part) : undefined);
  const condOf = (rail: string) => model.transitions.get(rail)?.conditions?.join(" · ") || undefined;
  return { regionName, partName, workflowOf, stepOf, condOf };
}

function buildRailTrace(
  r: DiagramTimeline["rails"][number],
  lookup: ReturnType<typeof buildNameLookup>,
  handoffs: ReadonlySet<string>,
): AtlasTrace {
  const ends = [{ end: r.from.part, direction: "in" }, { end: r.to.part, direction: "out" }] as const;
  return {
    title: r.label ?? lookup.condOf(r.id) ?? "Connection",
    kind: "rail",
    connections: ends.map(({ end, direction }) => {
      const step = lookup.stepOf(end);
      return { id: `${r.id}:${direction}`, direction, workflow: lookup.workflowOf(end), ...(step !== undefined ? { step } : {}), handoff: handoffs.has(r.id) };
    }),
  };
}

function buildPartConnections(
  flow: ReadonlyMap<string, "in" | "out">,
  railById: ReadonlyMap<string, DiagramTimeline["rails"][number]>,
  lookup: ReturnType<typeof buildNameLookup>,
  handoffs: ReadonlySet<string>,
): AtlasConnection[] {
  const connections: AtlasConnection[] = [];
  for (const [id, direction] of flow) {
    const r = railById.get(id);
    if (!r) continue;
    const end = direction === "out" ? r.to.part : r.from.part;
    const step = lookup.stepOf(end);
    const label = r.label ?? lookup.condOf(id);
    connections.push({
      id, direction, workflow: lookup.workflowOf(end),
      ...(step !== undefined ? { step } : {}), ...(label !== undefined ? { label } : {}), handoff: handoffs.has(id),
    });
  }
  return connections;
}

function traceTitle(model: AtlasMachineFlow, trace: string, lookup: ReturnType<typeof buildNameLookup>): string {
  const entity = model.selections.get(trace);
  if (entity?.type === "step") return lookup.partName.get(trace) ?? trace;
  const wfName = entity ? lookup.regionName.get(entity.workflowId) : undefined;
  return wfName ?? model.names.get(trace) ?? trace;
}

function buildTraceInfo(
  model: AtlasMachineFlow, diagram: DiagramTimeline | undefined,
  pointedRail: string | null, trace: string | null,
  flow: ReadonlyMap<string, "in" | "out">, handoffs: ReadonlySet<string>,
): AtlasTrace | null {
  const lookup = buildNameLookup(model);
  const railById = new Map((diagram?.rails ?? []).map((r) => [r.id, r]));
  if (pointedRail) {
    const r = railById.get(pointedRail);
    return r ? buildRailTrace(r, lookup, handoffs) : null;
  }
  if (!trace) return null;
  const kind = model.selections.get(trace)?.type === "step" ? "step" : "workflow";
  return {
    title: traceTitle(model, trace, lookup),
    kind,
    connections: buildPartConnections(flow, railById, lookup, handoffs),
  };
}

function makePartHandlers(model: AtlasMachineFlow, onOpen: ((workflowId: string) => void) | undefined) {
  const open = (id: string) => { const wfId = model.destinations.get(id); if (wfId) onOpen?.(wfId); };
  const stationOf = (id: string) => (model.stations.has(id) ? model.destinations.get(id) : undefined);
  const activate = (id: string) => {
    const entity = model.selections.get(id);
    const store = useUIStore.getState();
    const station = stationOf(id);
    if (station) { onOpen?.(station); store.openWorkflow(station); }
    else if (entity?.type === "workflow") store.openWorkflow(entity.workflowId);
    else if (entity?.type === "step") store.openStep(entity.stepId, entity.workflowId);
    else open(id);
  };
  const openPart = (id: string) => {
    const station = stationOf(id);
    if (model.destinations.has(id) && !station) open(id);
    else if (station && onOpen) onOpen(station);
    else activate(id);
  };
  return { activate, openPart };
}

function usePointerTrace(model: AtlasMachineFlow, pointed: string | null) {
  const [hover, setHover] = useState<string | null>(null);
  const [focus, setFocus] = useState<string | null>(null);
  const [latestInput, setLatestInput] = useState<"hover" | "focus">("hover");
  const valid = (id: string | null) => (id && (model.selections.has(id) || model.destinations.has(id)) ? id : null);
  if (hover && !valid(hover)) setHover(null);
  if (focus && !valid(focus)) setFocus(null);
  const inspect = (channel: "hover" | "focus", id: string | null) => {
    if (channel === "hover") setHover(id);
    else setFocus(id);
    if (id) setLatestInput(channel);
  };
  const trace = valid(pointed) ?? (latestInput === "hover" ? (valid(hover) ?? valid(focus)) : (valid(focus) ?? valid(hover)));
  return { trace, pointedValid: valid(pointed), inspect };
}

export function useAtlasPresentation(
  model: AtlasMachineFlow, diagram?: DiagramTimeline, query = "",
  onOpen?: (workflowId: string) => void, pointed: string | null = null,
) {
  const selection = useSelectedProjectEntitySelection();
  const edge = useUIStore((s) => s.project.hoveredEdgeId);
  const [hoverRail, setHoverRail] = useState<string | null>(null);
  const { trace, pointedValid, inspect } = usePointerTrace(model, pointed);

  const selected = findSelectedParts(model, selection);
  const pointedRail = diagram?.rails.some((r) => r.id === hoverRail) ? hoverRail : null;
  const inspectorRails = findInspectorRails(model, diagram, pointedRail, edge);
  const handoffs = new Set([...model.transitions].filter(([, t]) => t.targetWorkflowId !== t.workflowId).map(([id]) => id));
  const { traced, counts, rails, flow } = computeTraceGraph(model, diagram, trace ? new Set([trace]) : selected, trace, pointedRail, inspectorRails);
  const { activate, openPart } = makePartHandlers(model, onOpen);
  const hoverPart = (id: string | null) => { inspect("hover", id); };
  const focusPart = (id: string | null) => { inspect("focus", id); };

  const tracing = Boolean(trace ?? pointedRail);
  const interaction: DiagramInteraction = {
    onActivatePart: activate,
    ...(onOpen ? { onOpenPart: openPart } : {}),
    onHoverPart: hoverPart,
    onFocusPart: focusPart,
    activePart: [...selected][0] ?? null,
    pointedPart: pointedValid,
  };
  const presentation: FlowPresentation = {
    dimmed: computeDimmed(model, diagram, query, Boolean(trace) || inspectorRails.size > 0),
    counts, testIds: model.testIds, selected, traced, rails, handoffs, returns: model.returns, flow,
    ...(trace ? { preview: trace } : {}),
    onHoverRail: setHoverRail, onActivateRegion: activate, onHoverRegion: hoverPart, onFocusRegion: focusPart,
  };
  return {
    interaction, presentation,
    trace: buildTraceInfo(model, diagram, pointedRail, trace, flow, handoffs),
    traceId: trace,
    tracing,
  };
}
