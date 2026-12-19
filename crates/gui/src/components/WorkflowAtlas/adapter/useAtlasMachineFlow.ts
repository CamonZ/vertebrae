import { useMemo } from "react";
import type { JsonValue, PipelineSummary } from "../../../bindings";
import type { FlowRegistry } from "../../MachineDiagram/flow/registry";
import type { FlowSpec } from "../../MachineDiagram/flow/spec";
import { useLaidOutFlow } from "../../MachineDiagram/flow/useLaidOutFlow";
import { buildMachineFlow, type FlowViewOptions } from "./buildMachineFlow";

/**
 * The Atlas step canvas for `summary`'s workflows, laid out through the
 * compiler, worker and geometric cache shared with embedded flows. With a
 * `context` (the whole project's summary), handoffs to or from workflows
 * outside the canvas end at stubs naming them. With `flowView` (a factory),
 * only its expanded workflows are drawn at step level.
 */
export function useAtlasMachineFlow(
  summary: PipelineSummary,
  routeConfigs: ReadonlyMap<string, JsonValue | null> = new Map(),
  scope = "",
  {
    context,
    registry,
    flowView,
  }: {
    context?: PipelineSummary;
    registry?: FlowRegistry;
    flowView?: FlowViewOptions;
  } = {}
) {
  const adapted = useMemo(
    () => buildMachineFlow(summary, routeConfigs, scope, context, flowView),
    [summary, routeConfigs, scope, context, flowView]
  );
  const { structuralKey } = adapted;
  // Internal serialized data only. Structural equality keeps the shared hook's
  // input stable across live counts, hover/selection and recreated summaries.
  const spec = useMemo(
    () => (JSON.parse(structuralKey) as { spec: FlowSpec }).spec,
    [structuralKey]
  );
  // One region per workflow: each workflow is laid out (and cached) on its
  // own, so a workflow edit relays out only that workflow and the handoffs.
  const layout = useLaidOutFlow(spec, { ...(registry !== undefined ? { registry } : {}), composite: true });
  return { ...adapted, spec, layout };
}
