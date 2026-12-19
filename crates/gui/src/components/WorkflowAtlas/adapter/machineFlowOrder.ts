import type { PipelineWorkflow } from "../../../bindings";
import type { FlowSpec, PartSpec } from "../../MachineDiagram/flow/spec";
import type { SessionDirective } from "../inspector/routeSessions";
import type { AtlasSelection } from "../inspector/selection";
import type { Kind } from "../layout/types";

export const machineId = (...keys: string[]): string =>
  "atlas_" +
  keys
    .map((key) =>
      `${String(key.length)}_${Array.from({ length: key.length }, (_, i) => key.charCodeAt(i).toString(16).padStart(4, "0")).join("")}`,
    )
    .join("_");

export interface MachineTransition {
  readonly kind: "inferred" | "explicit" | "decision" | "handoff";
  readonly workflowId: string;
  readonly stepId?: string;
  readonly targetWorkflowId: string;
  readonly targetStepId?: string;
  readonly decisionId?: string;
  readonly decisionKey?: string;
  readonly session?: SessionDirective | null;
  readonly transitionId?: string;
  readonly transitionIds?: readonly string[];
  readonly conditions?: readonly string[];
}

export interface FlowViewOptions {
  readonly expanded: ReadonlySet<string>;
  readonly entries: ReadonlySet<string>;
}

export interface AtlasMachineFlow {
  readonly spec: FlowSpec;
  readonly structuralKey: string;
  readonly selections: ReadonlyMap<string, AtlasSelection>;
  readonly transitions: ReadonlyMap<string, MachineTransition>;
  readonly counts: ReadonlyMap<string, { total: number; running: number }>;
  readonly testIds: ReadonlyMap<string, string>;
  readonly diagnostics: readonly string[];
  readonly destinations: ReadonlyMap<string, string>;
  readonly stations: ReadonlySet<string>;
  readonly names: ReadonlyMap<string, string>;
  readonly kinds: ReadonlyMap<string, Kind>;
  readonly returns: ReadonlySet<string>;
}

export interface Anchor {
  readonly workflow: string;
  readonly slot: "lead" | "own" | "trail";
}

const SLOT = { lead: 0, own: 1, trail: 2 } as const;

export const workflowName = (wf: Pick<PipelineWorkflow, "name">): string =>
  wf.name || "Unnamed workflow";

export function factoryEntries(
  inside: readonly PipelineWorkflow[],
  all: readonly PipelineWorkflow[],
): Set<string> {
  const insideIds = new Set(inside.map((wf) => wf.id));
  const fedInside = new Set<string>();
  const fedOutside = new Set<string>();
  for (const wf of all) {
    for (const t of wf.transitions) {
      if (!insideIds.has(t.to_workflow_id) || t.to_workflow_id === wf.id) continue;
      (insideIds.has(wf.id) ? fedInside : fedOutside).add(t.to_workflow_id);
    }
  }
  const entries = new Set(
    inside.filter((wf) => fedOutside.has(wf.id) || !fedInside.has(wf.id)).map((wf) => wf.id),
  );
  if (entries.size === 0 && inside.length > 0) {
    const first = inside.reduce((a, b) => (b.display_order < a.display_order ? b : a));
    entries.add(first.id);
  }
  return entries;
}

export function reachable(workflows: readonly PipelineWorkflow[], from: string): Set<string> {
  const ids = new Set(workflows.map((wf) => wf.id));
  const next = new Map(
    workflows.map((wf) => [
      wf.id,
      wf.transitions.map((t) => t.to_workflow_id).filter((id) => ids.has(id) && id !== wf.id),
    ]),
  );
  const seen = new Set([from]);
  const queue = [from];
  while (queue.length > 0) {
    const cur = queue.pop();
    if (!cur) break;
    for (const id of next.get(cur) ?? []) {
      if (!seen.has(id)) {
        seen.add(id);
        queue.push(id);
      }
    }
  }
  return seen;
}

function rankedEntries(
  workflows: readonly PipelineWorkflow[],
  entries: ReadonlySet<string>,
): PipelineWorkflow[] {
  const reach = (id: string) => reachable(workflows, id).size;
  return workflows
    .filter((wf) => entries.has(wf.id))
    .sort((a, b) => reach(b.id) - reach(a.id) || a.display_order - b.display_order);
}

export function entryLabels(
  workflows: readonly PipelineWorkflow[],
  entries: ReadonlySet<string>,
): Map<string, string> {
  const spawns = workflows.some((wf) =>
    wf.workflow_steps.some((step) => step.step_type === "wait_children"),
  );
  return new Map(
    rankedEntries(workflows, entries).map((wf, i) => [wf.id, i > 0 && spawns ? "Spawned work" : "Starts here"]),
  );
}

function buildWorkflowAdjacency(workflows: readonly PipelineWorkflow[]) {
  const ids = new Set(workflows.map((wf) => wf.id));
  const out = new Map<string, Set<string>>(workflows.map((wf) => [wf.id, new Set()]));
  const into = new Map<string, Set<string>>(workflows.map((wf) => [wf.id, new Set()]));
  for (const wf of workflows) {
    for (const t of wf.transitions) {
      if (ids.has(t.to_workflow_id) && t.to_workflow_id !== wf.id) {
        out.get(wf.id)?.add(t.to_workflow_id);
        into.get(t.to_workflow_id)?.add(wf.id);
      }
    }
  }
  return { ids, out, into };
}

function peelEndpoints(
  remaining: Set<string>,
  byDisplay: readonly PipelineWorkflow[],
  out: Map<string, Set<string>>,
  into: Map<string, Set<string>>,
  left: PipelineWorkflow[],
  right: PipelineWorkflow[],
): void {
  const deg = (id: string, edges: Map<string, Set<string>>) =>
    [...(edges.get(id) ?? [])].filter((n) => remaining.has(n)).length;
  let moved = true;
  while (moved) {
    moved = false;
    for (const wf of byDisplay.filter((w) => remaining.has(w.id)).reverse()) {
      if (deg(wf.id, out) === 0) { right.unshift(wf); remaining.delete(wf.id); moved = true; }
    }
    for (const wf of byDisplay.filter((w) => remaining.has(w.id))) {
      if (deg(wf.id, into) === 0) { left.push(wf); remaining.delete(wf.id); moved = true; }
    }
  }
}

export function handoffOrder(
  workflows: readonly PipelineWorkflow[],
  entries: ReadonlySet<string>,
): PipelineWorkflow[] {
  const byDisplay = workflows.slice().sort((a, b) => a.display_order - b.display_order);
  const { ids, out, into } = buildWorkflowAdjacency(workflows);
  const remaining = new Set(ids);
  const deg = (id: string, edges: Map<string, Set<string>>) =>
    [...(edges.get(id) ?? [])].filter((n) => remaining.has(n)).length;
  const head = rankedEntries(workflows, entries);
  for (const wf of head) remaining.delete(wf.id);
  const left: PipelineWorkflow[] = [];
  const right: PipelineWorkflow[] = [];
  while (remaining.size > 0) {
    peelEndpoints(remaining, byDisplay, out, into, left, right);
    const rest = byDisplay.filter((wf) => remaining.has(wf.id));
    if (rest.length === 0) break;
    const best = rest.reduce((a, b) =>
      deg(b.id, out) - deg(b.id, into) > deg(a.id, out) - deg(a.id, into) ? b : a,
    );
    left.push(best);
    remaining.delete(best.id);
  }
  return [...head, ...left, ...right];
}

export function flowViewOrder(
  parts: readonly PartSpec[],
  anchors: ReadonlyMap<string, Anchor>,
  order: readonly PipelineWorkflow[],
): PartSpec[] {
  const rank = new Map(order.map((wf, i) => [wf.id, i]));
  const key = (p: PartSpec) => {
    const anchor = anchors.get(p.id);
    const r = anchor ? (rank.get(anchor.workflow) ?? order.length) : order.length;
    return r * 3 + (anchor ? SLOT[anchor.slot] : 1);
  };
  return parts
    .map((p, i) => ({ p, i, k: key(p) }))
    .sort((a, b) => a.k - b.k || a.i - b.i)
    .map(({ p }) => p);
}
