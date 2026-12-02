import type {
  JsonValue,
  PipelineSummary,
  PipelineWorkflow,
} from "../../../bindings";
import type {
  FlowSpec,
  PartSpec,
  RailSpec,
  RegionSpec,
} from "../../MachineDiagram/flow/spec";
import { decisionPort } from "../../MachineDiagram/flow/parts/topology";
import { workflowPortFor } from "../../MachineDiagram/flow/parts/workflow";
import {
  WORKFLOW_MAX_STEPS,
  isWorkflowStepType,
} from "../../MachineDiagram/parts/workflowSpec";
import type { AtlasSelection } from "../inspector/selection";
import {
  routeDecisions,
  transitionSessionLabels,
  type SessionDirective,
} from "../inspector/routeSessions";
import { buildAtlasModel } from "./buildAtlasModel";
import type { Kind } from "../layout/types";

/** IDs contain no endpoint separator, even when backend IDs contain punctuation. */
export const machineId = (...keys: string[]): string =>
  "atlas_" +
  keys
    .map(
      (key) =>
        `${key.length}_${Array.from({ length: key.length }, (_, i) => key.charCodeAt(i).toString(16).padStart(4, "0")).join("")}`
    )
    .join("_");

export interface MachineTransition {
  readonly kind: "inferred" | "explicit" | "decision" | "handoff";
  readonly workflowId: string;
  /** Absent on workflow-level handoffs: the backend does not supply an origin step. */
  readonly stepId?: string;
  readonly targetWorkflowId: string;
  readonly targetStepId?: string;
  readonly decisionId?: string;
  /** Distinguishes a rule named default from the default decision. */
  readonly decisionKey?: string;
  readonly session?: SessionDirective | null;
  readonly transitionId?: string;
  /** Every backend transition one aggregated handoff rail stands for. */
  readonly transitionIds?: readonly string[];
  /**
   * The conditions of an aggregated handoff, or of a loop back to an earlier
   * step. The rail itself is unlabelled; the connections list names them on
   * hover or selection.
   */
  readonly conditions?: readonly string[];
}

/** How the canvas draws a factory (the Flow view). */
export interface FlowViewOptions {
  /** Workflows drawn at step level; every other one is a single station. */
  readonly expanded: ReadonlySet<string>;
  /** Workflows where the factory's work starts, each marked "Starts here". */
  readonly entries: ReadonlySet<string>;
}

export interface AtlasMachineFlow {
  readonly spec: FlowSpec;
  /** Structural input identity, deliberately excluding counts and interaction state. */
  readonly structuralKey: string;
  readonly selections: ReadonlyMap<string, AtlasSelection>;
  readonly transitions: ReadonlyMap<string, MachineTransition>;
  readonly counts: ReadonlyMap<string, { total: number; running: number }>;
  /** `step-node-<name>` hooks, matching the Map canvas step nodes. */
  readonly testIds: ReadonlyMap<string, string>;
  readonly diagnostics: readonly string[];
  /** Handoff stubs, by part id, and the outside workflow each one names. */
  readonly destinations: ReadonlyMap<string, string>;
  /** Collapsed workflows (stations, with or without steps), by part id. */
  readonly stations: ReadonlySet<string>;
  /** Searchable names of steps and stubs, by part id. */
  readonly names: ReadonlyMap<string, string>;
  /** Step type of each step part, by part id (never derived from step names). */
  readonly kinds: ReadonlyMap<string, Kind>;
  /** Rails back to the same or an earlier step of their own workflow. */
  readonly returns: ReadonlySet<string>;
}

/** Where a part sits around its workflow in `flowView` order. */
interface Anchor {
  readonly workflow: string;
  readonly slot: "lead" | "own" | "trail";
}
const SLOT = { lead: 0, own: 1, trail: 2 } as const;

/** Display name of a workflow (an empty name is still a workflow). */
const workflowName = (wf: Pick<PipelineWorkflow, "name">) =>
  wf.name || "Unnamed workflow";

/**
 * The workflows of a factory where its work starts: each one that receives
 * work from outside the factory or from no workflow inside it. When every
 * workflow is fed from inside (one cycle), the first by display order is.
 */
export function factoryEntries(
  inside: readonly PipelineWorkflow[],
  all: readonly PipelineWorkflow[]
): Set<string> {
  const insideIds = new Set(inside.map((wf) => wf.id));
  const fedInside = new Set<string>();
  const fedOutside = new Set<string>();
  for (const wf of all)
    for (const t of wf.transitions) {
      if (!insideIds.has(t.to_workflow_id) || t.to_workflow_id === wf.id)
        continue;
      (insideIds.has(wf.id) ? fedInside : fedOutside).add(t.to_workflow_id);
    }
  const entries = new Set(
    inside
      .filter((wf) => fedOutside.has(wf.id) || !fedInside.has(wf.id))
      .map((wf) => wf.id)
  );
  if (entries.size === 0 && inside.length > 0)
    entries.add(
      inside.reduce((a, b) => (b.display_order < a.display_order ? b : a)).id
    );
  return entries;
}

/**
 * What each entry's marker says. Work starts at one place: the entry that
 * reaches the most workflows (ties by display order). Any other entry of a
 * factory that waits on children is where spawned child work begins; without
 * a wait step there is no telling, so it starts work too.
 */
export function entryLabels(
  workflows: readonly PipelineWorkflow[],
  entries: ReadonlySet<string>
): Map<string, string> {
  const spawns = workflows.some((wf) =>
    wf.workflow_steps.some((step) => step.step_type === "wait_children")
  );
  return new Map(
    rankedEntries(workflows, entries).map((wf, i) => [
      wf.id,
      i > 0 && spawns ? "Spawned work" : "Starts here",
    ])
  );
}

/** The entries, the one reaching the most workflows first (ties by display order). */
function rankedEntries(
  workflows: readonly PipelineWorkflow[],
  entries: ReadonlySet<string>
): PipelineWorkflow[] {
  const reach = (id: string) => reachable(workflows, id).size;
  return workflows
    .filter((wf) => entries.has(wf.id))
    .sort(
      (a, b) => reach(b.id) - reach(a.id) || a.display_order - b.display_order
    );
}

/** The workflows `from` hands work to, directly or not, itself included. */
function reachable(
  workflows: readonly PipelineWorkflow[],
  from: string
): Set<string> {
  const ids = new Set(workflows.map((wf) => wf.id));
  const next = new Map(
    workflows.map((wf) => [
      wf.id,
      wf.transitions
        .map((t) => t.to_workflow_id)
        .filter((id) => ids.has(id) && id !== wf.id),
    ])
  );
  const seen = new Set([from]);
  const queue = [from];
  while (queue.length)
    for (const id of next.get(queue.pop()!) ?? [])
      if (!seen.has(id)) {
        seen.add(id);
        queue.push(id);
      }
  return seen;
}

/**
 * Workflows in handoff order: the entries first (the main one leading), then the rest ordered so
 * that as few handoffs as possible point back up the order (Eades, Lin and
 * Smyth's greedy feedback-arc heuristic). Workflows that only receive work
 * gather at the end, those that only hand it on near the front, and ties
 * keep display order. A handoff to a workflow earlier in this order is a
 * return.
 */
export function handoffOrder(
  workflows: readonly PipelineWorkflow[],
  entries: ReadonlySet<string>
): PipelineWorkflow[] {
  const byDisplay = workflows
    .slice()
    .sort((a, b) => a.display_order - b.display_order);
  const ids = new Set(workflows.map((wf) => wf.id));
  const out = new Map<string, Set<string>>();
  const into = new Map<string, Set<string>>();
  for (const wf of workflows) {
    out.set(wf.id, new Set());
    into.set(wf.id, new Set());
  }
  for (const wf of workflows)
    for (const t of wf.transitions)
      if (ids.has(t.to_workflow_id) && t.to_workflow_id !== wf.id) {
        out.get(wf.id)!.add(t.to_workflow_id);
        into.get(t.to_workflow_id)!.add(wf.id);
      }
  const remaining = new Set(ids);
  const degree = (id: string, edges: Map<string, Set<string>>) =>
    [...edges.get(id)!].filter((n) => remaining.has(n)).length;
  const head = rankedEntries(workflows, entries);
  for (const wf of head) remaining.delete(wf.id);
  const left: PipelineWorkflow[] = [];
  const right: PipelineWorkflow[] = [];
  const pending = () => byDisplay.filter((wf) => remaining.has(wf.id));
  while (remaining.size > 0) {
    let moved = true;
    while (moved) {
      moved = false;
      // Sinks go to the end; the last found sits furthest left of them.
      for (const wf of pending().reverse())
        if (degree(wf.id, out) === 0) {
          right.unshift(wf);
          remaining.delete(wf.id);
          moved = true;
        }
      for (const wf of pending())
        if (degree(wf.id, into) === 0) {
          left.push(wf);
          remaining.delete(wf.id);
          moved = true;
        }
    }
    const rest = pending();
    if (rest.length === 0) break;
    const best = rest.reduce((a, b) =>
      degree(b.id, out) - degree(b.id, into) >
      degree(a.id, out) - degree(a.id, into)
        ? b
        : a
    );
    left.push(best);
    remaining.delete(best.id);
  }
  return [...head, ...left, ...right];
}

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

/**
 * Additive bridge for an already scoped summary. No config fetching or routing.
 * Ordered adjacency remains an inferred link, even without a backend transition.
 * Explicit decisions replace that link to the same target, each on its own port.
 * Workflow handoffs originate at a neutral shared logical endpoint,
 * never at a guessed finish/route step. Empty workflows retain this endpoint.
 *
 * With a `context` (the whole project's summary), a handoff to a workflow
 * outside `summary` ends at a short stub naming its destination workflow, and
 * a handoff into `summary` from outside starts at a stub naming its source,
 * so no connection is dropped. Without one they are diagnosed and omitted.
 *
 * With `flowView` (a factory), only the `expanded` workflows are drawn at
 * step level; every other one is a single `workflow` station whose ports name
 * where it hands work. Handoffs join one rail per pair of ends, unlabelled,
 * with their conditions kept for the connections list. Each entry gets a
 * "Starts here" marker, and parts follow handoff order so the forward path
 * runs left to right and every handoff back is drawn as a return.
 */
export function buildMachineFlow(
  summary: PipelineSummary,
  routeConfigs: ReadonlyMap<string, JsonValue | null> = new Map(),
  scope = "",
  context?: PipelineSummary,
  flowView?: FlowViewOptions
): AtlasMachineFlow {
  const model = buildAtlasModel(summary, routeConfigs);
  const parts: PartSpec[] = [];
  const rails: RailSpec[] = [];
  const stepOrder = new Map(model.steps.map((s, i) => [s.stepId, i]));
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
  const known = new Map(
    (context ?? summary).workflows.map((wf) => [wf.id, wf])
  );
  const collapsed = (id: string) => !!flowView && !flowView.expanded.has(id);
  /** The canvas workflow each part belongs beside, for `flowView` order. */
  const anchors = new Map<string, Anchor>();
  const stubs = new Set<string>();
  /** A stub part naming a workflow elsewhere (one per end and pair). */
  const stub = (
    direction: "out" | "in",
    inside: string,
    outside: PipelineWorkflow,
    where = "outside this view"
  ) => {
    const id = machineId("stub", direction, inside, outside.id);
    if (!stubs.has(id)) {
      stubs.add(id);
      anchors.set(id, {
        workflow: inside,
        slot: direction === "in" ? "lead" : "trail",
      });
      destinations.set(id, outside.id);
      searchNames.set(id, outside.name);
      parts.push({
        id,
        kind: "topology endpoint",
        label: direction === "out" ? `→ ${outside.name}` : `${outside.name} →`,
        job:
          direction === "out"
            ? `Handoff to ${outside.name}, ${where}`
            : `Handoff from ${outside.name}, ${where}`,
        scale: 0.5,
      });
    }
    return id;
  };
  const endpoint = (wf: string) => machineId("workflow", wf);
  const stepPart = (wf: string, step: string) => machineId("step", wf, step);

  function destination(wf: PipelineWorkflow, requested: string | null): string {
    if (requested && wf.workflow_steps.some((step) => step.id === requested))
      return requested;
    if (requested)
      diagnostics.push(
        `Workflow ${wf.id}: missing target ${requested}; using initial/first/logical endpoint`
      );
    if (
      wf.initial_step_id &&
      wf.workflow_steps.some((step) => step.id === wf.initial_step_id)
    )
      return wf.initial_step_id;
    if (wf.initial_step_id)
      diagnostics.push(
        `Workflow ${wf.id}: missing initial step ${wf.initial_step_id}`
      );
    return (
      wf.workflow_steps.slice().sort((a, b) => a.step_order - b.step_order)[0]
        ?.id ?? ""
    );
  }
  function target(wf: PipelineWorkflow, requested: string | null) {
    // A station has one way in; the step a handoff enters stays in metadata.
    if (collapsed(wf.id)) return { part: endpoint(wf.id), step: "" };
    const step = destination(wf, requested);
    return { part: step ? stepPart(wf.id, step) : endpoint(wf.id), step };
  }
  function rail(
    id: string,
    from: string,
    to: string,
    metadata: MachineTransition,
    label?: string
  ) {
    // A loop's condition would ride its long return lane; it waits for hover
    // or selection like a handoff's.
    const back = loopsBack(metadata);
    if (back) returns.add(id);
    const quiet = !!label && back;
    rails.push({
      id,
      from,
      to,
      ...(label && !quiet ? { label } : {}),
      conditional: metadata.kind === "decision",
    });
    transitions.set(
      id,
      quiet ? { ...metadata, conditions: [label] } : metadata
    );
  }
  /** A rail back to the same or an earlier step of its own workflow. */
  function loopsBack(t: MachineTransition) {
    if (t.targetWorkflowId !== t.workflowId || !t.stepId || !t.targetStepId)
      return false;
    const from = stepOrder.get(t.stepId);
    const to = stepOrder.get(t.targetStepId);
    return from !== undefined && to !== undefined && to <= from;
  }

  for (const wf of model.workflows) {
    const id = endpoint(wf.id);
    anchors.set(id, { workflow: wf.id, slot: "own" });
    if (collapsed(wf.id)) {
      // Drawn as one station once its handoffs are known (below). Opening
      // it expands the workflow to its steps.
      destinations.set(id, wf.id);
      stations.add(id);
      searchNames.set(id, workflowName(wf));
      counts.set(id, { total: wf.total, running: wf.running });
      testIds.set(id, `workflow-station-${workflowName(wf)}`);
      continue;
    }
    selections.set(id, { type: "workflow", workflowId: wf.id });
    selections.set(machineId("region", wf.id), {
      type: "workflow",
      workflowId: wf.id,
    });
    counts.set(id, { total: wf.total, running: wf.running });
    // A small handle docked on the workflow's edge: the region names the
    // workflow, so the handle only says what leaves through it.
    const handsOff =
      workflows
        .get(wf.id)
        ?.transitions.some(
          (t) =>
            workflows.has(t.to_workflow_id) ||
            (!!context && known.has(t.to_workflow_id))
        ) ?? false;
    parts.push({
      id,
      kind: "topology endpoint",
      label: handsOff ? "handoffs" : "no handoffs",
      job: "Logical workflow handoff endpoint; runtime source step unknown",
      scale: 0.5,
    });
    const members = [id];
    const steps = model.steps.filter((step) => step.workflowId === wf.id);
    for (const [index, step] of steps.entries()) {
      const partId = stepPart(wf.id, step.stepId);
      const selection: AtlasSelection = {
        type: "step",
        workflowId: wf.id,
        stepId: step.stepId,
      };
      selections.set(partId, selection);
      counts.set(partId, { total: step.total, running: step.running });
      testIds.set(partId, `step-node-${step.name}`);
      members.push(partId);
      const next = steps[index + 1];
      const sessionLabels = transitionSessionLabels(
        step.transitionSessions,
        (id) => steps.find((s) => s.stepId === id)?.name ?? id
      );
      const config = routeConfigs.get(step.stepId);
      const decisions = step.kind === "route" ? routeDecisions(config) : [];
      if (step.kind === "route" && decisions.length === 0)
        diagnostics.push(
          `Route ${step.stepId}: unknown/empty config; only summary transitions and inferred order are shown`
        );
      if (
        !step.stepType ||
        ![
          "llm_inference",
          "structured_inference",
          "execute",
          "route",
          "human_input",
          "wait_children",
          "stop",
          "finish",
        ].includes(step.stepType)
      )
        diagnostics.push(
          `Step ${step.stepId}: unknown type ${step.stepType ?? "null"}; neutral process fallback`
        );
      // Duplicate rule IDs are malformed but must not collapse rails or ports.
      const frequencies = new Map<string, number>();
      for (const d of decisions.filter((d) => d.key !== "default"))
        frequencies.set(d.label, (frequencies.get(d.label) ?? 0) + 1);
      const usedNames = new Set<string>();
      const decisionNames = decisions.map((d) => {
        if (d.key === "default") return "default";
        let name =
          (frequencies.get(d.label) ?? 0) > 1
            ? `${d.label} [${d.key}]`
            : d.label;
        while (usedNames.has(name)) name += ` [${d.key}]`;
        usedNames.add(name);
        return name;
      });
      const names = decisionNames.filter(
        (_, i) => decisions[i].key !== "default"
      );
      if ([...frequencies.values()].some((n) => n > 1))
        diagnostics.push(
          `Route ${step.stepId}: duplicate decision IDs disambiguated by rule position`
        );
      // Reserve an injective namespace for synthetic ports without colliding with rule IDs.
      const syntheticName = (label: string) => {
        let name = label;
        while (names.includes(name)) name += " (inferred)";
        names.push(name);
        return name;
      };
      const linked = new Set<string>();
      for (const [i, d] of decisions.entries()) {
        const inScope = d.targetWorkflowId
          ? workflows.get(d.targetWorkflowId)
          : workflows.get(wf.id);
        // A decision handing off outside the scope ends at a stub naming it.
        const outside =
          !inScope && d.targetWorkflowId && context
            ? known.get(d.targetWorkflowId)
            : undefined;
        const toWorkflow = inScope ?? outside;
        if (!toWorkflow || (!d.targetStepId && !d.targetWorkflowId)) {
          diagnostics.push(
            `Route ${step.stepId} decision ${d.label}: unresolved destination`
          );
          continue;
        }
        let to: { part: string; step: string };
        if (outside) to = { part: stub("out", wf.id, outside), step: "" };
        else if (d.targetWorkflowId) to = target(toWorkflow, null);
        else if (toWorkflow.workflow_steps.some((s) => s.id === d.targetStepId))
          to = {
            part: stepPart(wf.id, d.targetStepId!),
            step: d.targetStepId!,
          };
        else {
          diagnostics.push(
            `Route ${step.stepId} decision ${d.label}: dangling step ${d.targetStepId}`
          );
          continue;
        }
        if (toWorkflow.id === wf.id) linked.add(to.step);
        rail(
          machineId(
            "decision",
            wf.id,
            step.stepId,
            d.key === "default" ? "default" : "rule",
            decisionNames[i]
          ),
          `${partId}.${d.key === "default" ? "default" : decisionPort(decisionNames[i])}`,
          `${to.part}.in`,
          {
            kind: "decision",
            workflowId: wf.id,
            stepId: step.stepId,
            targetWorkflowId: toWorkflow.id,
            ...(to.step ? { targetStepId: to.step } : {}),
            decisionId: d.label,
            decisionKey: d.key,
            session: d.session,
          },
          `${d.label} · ${d.session?.mode ?? "new"}${d.session?.stepId && d.session.stepId !== to.step ? ` · ${steps.find((s) => s.stepId === d.session?.stepId)?.name ?? d.session.stepId}` : ""}`
        );
      }
      // Keep declared transitions (including loops) and ordered adjacency distinct in metadata.
      const targets = new Set(step.transitionsTo);
      if (next) targets.add(next.stepId);
      const validTargets = [...targets].filter((targetId) => {
        if (linked.has(targetId)) return false;
        if (steps.some((s) => s.stepId === targetId)) return true;
        diagnostics.push(
          `Step ${step.stepId}: dangling transition ${targetId}`
        );
        return false;
      });
      let outgoing = partId;
      // A finish has no runtime output port. Preserve unusual ordered/explicit links
      // on a separately labelled logical endpoint instead of inventing one on finish.
      if (step.kind === "finish" && validTargets.length > 0) {
        outgoing = machineId("ordering", wf.id, step.stepId);
        members.push(outgoing);
        selections.set(outgoing, selection);
        parts.push({
          id: outgoing,
          kind: "topology endpoint",
          label: `${step.name} · logical ordering`,
          job: "Ordering/declared links only; finish has no runtime output",
        });
        diagnostics.push(
          `Finish ${step.stepId}: outgoing links use a logical ordering endpoint`
        );
      }
      for (const targetId of validTargets) {
        const explicit = step.transitionsTo.includes(targetId);
        const name =
          step.kind === "route"
            ? syntheticName(
                `${explicit ? "Transition" : "Inferred next"} → ${steps.find((s) => s.stepId === targetId)!.name}`
              )
            : "out";
        const label =
          step.kind === "route" ? undefined : sessionLabels.get(targetId);
        rail(
          machineId("transition", wf.id, step.stepId, targetId),
          `${outgoing}.${step.kind === "route" ? decisionPort(name) : "out"}`,
          `${stepPart(wf.id, targetId)}.in`,
          {
            kind: explicit ? "explicit" : "inferred",
            workflowId: wf.id,
            stepId: step.stepId,
            targetWorkflowId: wf.id,
            targetStepId: targetId,
          },
          label
        );
      }
      kinds.set(partId, step.kind);
      searchNames.set(partId, step.name);
      parts.push({
        id: partId,
        kind: PART_KIND[step.kind],
        label: step.name,
        props: {
          topology: true,
          ...(step.kind === "route"
            ? {
                decisions: names,
                defaultDecision: decisions.some((d) => d.key === "default"),
              }
            : {}),
          ...(step.kind === "stop" || step.kind === "finish"
            ? { form: step.kind }
            : {}),
        },
      });
    }
    for (const member of members)
      anchors.set(member, { workflow: wf.id, slot: "own" });
    regions.push({
      id: machineId("region", wf.id),
      label: wf.name,
      liveHeader: true,
      parts: members,
    });
  }
  // Handoffs: one rail per backend transition, or with `flowView` one per
  // pair of ends. Each end is a canvas workflow, or a stub naming one outside.
  interface Link {
    readonly from: string;
    /** The station or endpoint the link leaves, when it leaves the canvas' own workflow. */
    readonly fromWorkflow: PipelineWorkflow;
    readonly to: string;
    readonly toWorkflow: PipelineWorkflow;
    readonly targetStep: string;
    readonly ids: string[];
    readonly labels: string[];
  }
  const links = new Map<string, Link>();
  const link = (
    fromWorkflow: PipelineWorkflow,
    from: string,
    toWorkflow: PipelineWorkflow,
    to: { part: string; step: string },
    transition: PipelineWorkflow["transitions"][number]
  ) => {
    const key = flowView ? `${from}>${to.part}` : transition.id;
    const entry = links.get(key) ?? {
      from,
      fromWorkflow,
      to: to.part,
      toWorkflow,
      targetStep: to.step,
      ids: [],
      labels: [],
    };
    entry.ids.push(transition.id);
    if (transition.label && !entry.labels.includes(transition.label))
      entry.labels.push(transition.label);
    links.set(key, entry);
  };
  for (const wf of summary.workflows) {
    for (const transition of wf.transitions) {
      const toWorkflow = workflows.get(transition.to_workflow_id);
      if (toWorkflow) {
        link(
          wf,
          endpoint(wf.id),
          toWorkflow,
          target(toWorkflow, transition.target_step_id),
          transition
        );
        continue;
      }
      const outside = context ? known.get(transition.to_workflow_id) : null;
      if (!outside) {
        diagnostics.push(
          `Handoff ${transition.id}: destination workflow outside scope or missing`
        );
        continue;
      }
      link(
        wf,
        endpoint(wf.id),
        outside,
        {
          part: stub("out", wf.id, outside),
          step: transition.target_step_id ?? "",
        },
        transition
      );
    }
  }
  // Handoffs into the scope from outside start at a stub naming their source.
  for (const wf of context?.workflows ?? []) {
    if (workflows.has(wf.id)) continue;
    for (const transition of wf.transitions) {
      const toWorkflow = workflows.get(transition.to_workflow_id);
      if (!toWorkflow) continue;
      link(
        wf,
        stub("in", toWorkflow.id, wf),
        toWorkflow,
        target(toWorkflow, transition.target_step_id),
        transition
      );
    }
  }

  // A workflow fed by three or more others on the canvas (an end such as
  // Finished, or an exception queue) keeps one rail: from the main line (the
  // workflows the first entry reaches) when it can, from the feeder nearest
  // it in handoff order. Every other feeder ends at a stub naming it, like a
  // net label, instead of a long wire across the canvas.
  const order = flowView
    ? handoffOrder(summary.workflows, flowView.entries)
    : [];
  const rank = new Map(order.map((wf, i) => [wf.id, i]));
  if (flowView) {
    const main = order[0]
      ? reachable(summary.workflows, order[0].id)
      : new Set<string>();
    const feeders = new Map<string, Link[]>();
    for (const l of links.values())
      if (
        workflows.has(l.fromWorkflow.id) &&
        l.fromWorkflow.id !== l.toWorkflow.id &&
        workflows.has(l.toWorkflow.id)
      )
        feeders.set(l.toWorkflow.id, [
          ...(feeders.get(l.toWorkflow.id) ?? []),
          l,
        ]);
    for (const [to, fed] of feeders) {
      const sources = new Set(fed.map((l) => l.fromWorkflow.id));
      if (sources.size < 3) continue;
      const score = (l: Link) =>
        (main.has(l.fromWorkflow.id) ? order.length : 0) +
        rank.get(l.fromWorkflow.id)!;
      const nearest = fed.reduce((a, b) => (score(b) > score(a) ? b : a));
      for (const l of fed) {
        if (l.fromWorkflow.id === nearest.fromWorkflow.id) continue;
        const key = [...links].find(([, v]) => v === l)![0];
        links.delete(key);
        const part = stub(
          "out",
          l.fromWorkflow.id,
          workflows.get(to)!,
          "drawn once on this canvas"
        );
        const prior = links.get(`${l.from}>${part}`);
        links.set(`${l.from}>${part}`, {
          ...l,
          to: part,
          ids: [...(prior?.ids ?? []), ...l.ids],
          labels: [...new Set([...(prior?.labels ?? []), ...l.labels])],
        });
      }
    }
  }

  // A station's ports name the workflows it hands work to (made unique).
  // The first port is the straight one: the next workflow along the handoff
  // order, then later ones, returns, and stubs last.
  const portOrder = (l: Link) => [
    Number(stubs.has(l.to)),
    Number(
      (rank.get(l.toWorkflow.id) ?? 0) <= (rank.get(l.fromWorkflow.id) ?? 0)
    ),
    rank.get(l.toWorkflow.id) ?? 0,
  ];
  const sortedLinks = flowView
    ? [...links.values()].sort((a, b) => {
        const [x, y] = [portOrder(a), portOrder(b)];
        return x[0] - y[0] || x[1] - y[1] || x[2] - y[2];
      })
    : [...links.values()];
  const stationTargets = new Map<string, Map<string, string>>();
  for (const l of sortedLinks) {
    if (!collapsed(l.fromWorkflow.id) || !workflows.has(l.fromWorkflow.id))
      continue;
    const targets = stationTargets.get(l.fromWorkflow.id) ?? new Map();
    if (!targets.has(l.toWorkflow.id)) {
      const taken = new Set(targets.values());
      let label = workflowName(l.toWorkflow);
      for (let n = 2; taken.has(label); n++)
        label = `${workflowName(l.toWorkflow)} (${n})`;
      targets.set(l.toWorkflow.id, label);
    }
    stationTargets.set(l.fromWorkflow.id, targets);
  }
  const stationProps = new Map<
    string,
    { steps: string[]; transitions: string[]; mainLine: boolean }
  >();
  for (const wf of summary.workflows) {
    if (!collapsed(wf.id)) continue;
    const id = endpoint(wf.id);
    const name = workflowName(wf);
    const steps = wf.workflow_steps
      .slice()
      .sort((a, b) => a.step_order - b.step_order)
      .map((step) =>
        isWorkflowStepType(step.step_type) ? step.step_type : "execute"
      );
    if (steps.length === 0) {
      // A station draws at least one lamp: an empty workflow is a labelled
      // endpoint rather than an invented step.
      parts.push({
        id,
        kind: "topology endpoint",
        label: `${name} · no steps`,
        job: "Workflow without steps",
      });
      continue;
    }
    if (steps.length > WORKFLOW_MAX_STEPS)
      diagnostics.push(
        `Workflow ${wf.id}: ${steps.length} steps; the station lamps the first ${WORKFLOW_MAX_STEPS}`
      );
    const props = {
      steps: steps.slice(0, WORKFLOW_MAX_STEPS),
      transitions: [...(stationTargets.get(wf.id)?.values() ?? [])],
      mainLine: true,
      // Configured structure: neutral, so the station shows its live count.
      topology: true,
    };
    stationProps.set(wf.id, props);
    parts.push({
      id,
      kind: "workflow",
      label: name,
      // Named to assistive tech; the lamps already show it (hidden below).
      job: `${steps.length} step${steps.length === 1 ? "" : "s"}`,
      props,
    });
  }

  // The layout keeps a part's first plain rail straight (port order above).
  for (const l of sortedLinks) {
    const station = stationProps.get(l.fromWorkflow.id);
    const port =
      station && l.from === endpoint(l.fromWorkflow.id)
        ? workflowPortFor(
            station,
            stationTargets.get(l.fromWorkflow.id)!.get(l.toWorkflow.id)!
          )
        : "out";
    const id =
      l.ids.length === 1
        ? machineId("handoff", l.ids[0])
        : machineId("handoffs", l.from, l.to);
    rail(
      id,
      `${l.from}.${port}`,
      `${l.to}.in`,
      {
        kind: "handoff",
        workflowId: l.fromWorkflow.id,
        targetWorkflowId: l.toWorkflow.id,
        ...(l.targetStep ? { targetStepId: l.targetStep } : {}),
        transitionId: l.ids[0],
        ...(flowView ? { transitionIds: l.ids, conditions: l.labels } : {}),
      },
      flowView ? undefined : l.labels[0]
    );
  }

  // Where the factory's work starts: a marker leading into each entry.
  const markers = new Set<string>();
  const entryLabel = flowView
    ? entryLabels(summary.workflows, flowView.entries)
    : new Map<string, string>();
  for (const wf of summary.workflows) {
    const label = entryLabel.get(wf.id);
    if (!label) continue;
    const id = machineId("entry", wf.id);
    markers.add(id);
    anchors.set(id, { workflow: wf.id, slot: "lead" });
    parts.push({
      id,
      kind: "topology endpoint",
      label,
      // Named to assistive tech; on the canvas the rail shows where.
      job:
        label === "Starts here"
          ? `Work enters ${workflowName(wf)} here`
          : `Spawned child work enters ${workflowName(wf)} here`,
    });
    rails.push({
      id: machineId("entry", wf.id, "rail"),
      from: `${id}.out`,
      to: `${target(wf, null).part}.in`,
    });
  }

  const ordered = flowView
    ? flowViewOrder(parts, anchors, order)
    : // Inbound stubs lead the spec: the layout reads spec order as flow
      // order, so a stub listed after its target would be drawn as a return.
      [
        ...parts.filter((p) => isInbound(p)),
        ...parts.filter((p) => !isInbound(p)),
      ];
  function isInbound(p: PartSpec) {
    return destinations.has(p.id) && p.id.startsWith(machineId("stub", "in"));
  }
  const spec: FlowSpec = {
    version: 1,
    // Step names always show, their types on hover or focus. A station's
    // lamps and an entry marker's rail say what their job line would, so it
    // stays in the accessible name only. Stub and endpoint labels name where a connection leads, so they
    // always show.
    parts: ordered.map((p) =>
      kinds.has(p.id)
        ? { ...p, labels: { title: "shown", subtitle: "hover" } }
        : p.kind === "workflow" || markers.has(p.id)
          ? { ...p, labels: { title: "shown", subtitle: "hidden" } }
          : p
    ),
    rails,
    regions,
  };
  return {
    spec,
    structuralKey: JSON.stringify({ scope, spec }),
    selections,
    transitions,
    counts,
    testIds,
    diagnostics,
    destinations,
    stations,
    names: searchNames,
    kinds,
    returns,
  };
}

/**
 * Parts in handoff order: each workflow's parts, led by its entry marker
 * and the stubs bringing work in, and followed by the stubs taking work out.
 */
function flowViewOrder(
  parts: readonly PartSpec[],
  anchors: ReadonlyMap<string, Anchor>,
  order: readonly PipelineWorkflow[]
): PartSpec[] {
  const rank = new Map(order.map((wf, i) => [wf.id, i]));
  const key = (p: PartSpec) => {
    const anchor = anchors.get(p.id);
    const r = anchor
      ? (rank.get(anchor.workflow) ?? order.length)
      : order.length;
    return r * 3 + (anchor ? SLOT[anchor.slot] : 1);
  };
  // Stable: within one slot, parts keep their creation order (step order).
  return parts
    .map((p, i) => ({ p, i, k: key(p) }))
    .sort((a, b) => a.k - b.k || a.i - b.i)
    .map(({ p }) => p);
}
