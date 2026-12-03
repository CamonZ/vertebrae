import { useEffect, useMemo } from "react";
import { createPortal } from "react-dom";
import {
  FlowScene,
  type FlowSceneProps,
} from "../../MachineDiagram/flow/FlowDiagram";
import type { AtlasMachineFlow } from "./buildMachineFlow";
import { ConnectionsPanel } from "./ConnectionsPanel";
import { useAtlasPresentation } from "./useAtlasPresentation";
import type { PartWork } from "../../MachineDiagram/flow/partWork";

/** Shared scene with the Atlas inspector bridge; its host owns layout and camera. */
export function AtlasMachineScene({
  model,
  query,
  panelHost,
  onOpen,
  pointed = null,
  onTrace,
  work,
  ...scene
}: Omit<FlowSceneProps, "interaction" | "presentation"> & {
  /** Expands the outside workflow a handoff stub names. */
  onOpen?: (workflowId: string) => void;
  model: AtlasMachineFlow;
  query?: string;
  /** Where the connections list of a hovered element goes (outside the camera). */
  panelHost?: HTMLElement | null;
  /** A part pointed at from outside the scene; it traces like a hover. */
  pointed?: string | null;
  /** Reports the part (or region) the trace is on, for a list beside it. */
  onTrace?: (id: string | null) => void;
  /** Live work per step part (active TaskRuns), from `useAtlasWork`. */
  work?: ReadonlyMap<string, PartWork>;
}) {
  const { trace, traceId, tracing, ...live } = useAtlasPresentation(
    model,
    scene.diagram,
    query,
    onOpen,
    pointed
  );
  useEffect(() => onTrace?.(traceId), [onTrace, traceId]);
  const presentation = useMemo(
    () => (work ? { ...live.presentation, work } : live.presentation),
    [live.presentation, work]
  );
  return (
    <div className="uv-machine-layer" data-tracing={tracing || undefined}>
      <FlowScene {...scene} {...live} presentation={presentation} />
      {panelHost &&
        trace &&
        createPortal(<ConnectionsPanel trace={trace} />, panelHost)}
    </div>
  );
}
