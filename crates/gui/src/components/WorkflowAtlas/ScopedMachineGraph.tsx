import { useEffect, useMemo, useRef, useState } from "react";
import type {
  JsonValue,
  PipelineSummary,
  PipelineWorkflow,
} from "../../bindings";
import { useAtlasMachineFlow } from "./adapter/useAtlasMachineFlow";
import {
  entryLabels,
  handoffOrder,
  type FlowViewOptions,
} from "./adapter/buildMachineFlow";
import { AtlasMachineScene } from "./adapter/AtlasMachineScene";
import { useAtlasWork } from "./adapter/useAtlasWork";
import { FollowRun } from "./FollowRun";
import { TaskRunMotion } from "./adapter/TaskRunMotion";
import { usePanZoom, type PanZoomTransform } from "./hooks/usePanZoom";
import { ZoomWidget } from "./ZoomWidget";
import { weightBand } from "../MachineDiagram/weightBand";
import { useEntityPanelStore } from "../../stores/entityPanelStore";
import { WorkflowIndex } from "./WorkflowIndex";

const NO_ENTRIES: ReadonlySet<string> = new Set();

interface Props {
  /** The whole project's summary: handoffs to workflows off the canvas end at stubs naming them. */
  summary: PipelineSummary;
  /** The workflows the canvas draws, one region each. */
  workflows: readonly PipelineWorkflow[];
  routeConfigs: ReadonlyMap<string, JsonValue | null>;
  scope: string;
  query: string;
  cameraSnapshot?: { current: PanZoomTransform | null };
  /** Shows a workflow's steps on the canvas (a station or a stub opened). */
  onOpen?: (workflowId: string) => void;
  /** A factory: only its expanded workflows are drawn at step level. */
  flowView?: FlowViewOptions;
  /** Shows or hides a workflow's steps (factories only). */
  onToggle?: (workflowId: string) => void;
}

/**
 * Renders the selected workflows in one machine scene. The host retains the
 * camera for this scope when the user switches views.
 */
export function ScopedMachineGraph(props: Props) {
  const [attempt, setAttempt] = useState(0);
  return (
    <MachineGraph
      key={attempt}
      {...props}
      retry={() => setAttempt((n) => n + 1)}
    />
  );
}

function MachineGraph({
  summary,
  workflows,
  routeConfigs,
  scope,
  query,
  retry,
  cameraSnapshot,
  onOpen,
  flowView,
  onToggle,
}: Props & { retry: () => void }) {
  const canvasSummary = useMemo(
    () => ({ ...summary, workflows: [...workflows] }),
    [summary, workflows]
  );
  const model = useAtlasMachineFlow(canvasSummary, routeConfigs, scope, {
    context: summary,
    flowView,
  });
  const work = useAtlasWork(model);
  const state = model.layout;
  const diagram =
    state.status === "done" && state.result.ok
      ? state.result.flow.arrangements[0]
      : null;
  const canvas = useRef<HTMLDivElement>(null);
  const [panelHost, setPanelHost] = useState<HTMLDivElement | null>(null);
  const camera = usePanZoom(
    canvas,
    { w: diagram?.width ?? 0, h: diagram?.height ?? 0 },
    {
      min: 0.04,
      max: 2.4,
      // Room for port labels (incoming-route names) left of the first station.
      pad: 220,
      initialTransform: cameraSnapshot?.current ?? undefined,
    }
  );
  const fit = camera.fit;
  useEffect(() => {
    // Automatic fits remain automatic after remounts. In particular, exiting
    // while layout is pending must not persist the initial identity transform.
    if (cameraSnapshot)
      cameraSnapshot.current = camera.userControlled
        ? { s: camera.scale, x: camera.x, y: camera.y }
        : null;
  }, [cameraSnapshot, camera.scale, camera.x, camera.y, camera.userControlled]);
  // Geometry identity changes only after a structural edit. Presentation updates
  // retain both the compiled arrangement and the user's camera transform.
  useEffect(() => {
    if (diagram && !camera.userControlled) fit();
  }, [diagram, fit, camera.userControlled]);
  const [following, setFollowing] = useState(false);
  const [scene, setScene] = useState<HTMLDivElement | null>(null);
  // The list beside the scene and the scene trace each other: a row pointed
  // at here traces its part there, and the part traced there lights its row.
  const [pointed, setPointed] = useState<string | null>(null);
  const [traced, setTraced] = useState<string | null>(null);
  const entries = flowView?.entries ?? NO_ENTRIES;
  const listed = useMemo(
    () => (flowView ? handoffOrder(workflows, entries) : workflows),
    [flowView, workflows, entries]
  );
  const entryNames = useMemo(
    () => entryLabels(workflows, entries),
    [workflows, entries]
  );
  const isExpanded = (id: string) => !flowView || flowView.expanded.has(id);
  const what = flowView ? "factory flow" : "step graph";
  const activateStep = (workflowId: string, stepId: string) => {
    if (!isExpanded(workflowId)) onOpen?.(workflowId);
    useEntityPanelStore.getState().openStep(stepId, workflowId);
  };
  return (
    <div className="uv-machine-graph">
      <WorkflowIndex
        workflows={listed}
        isExpanded={isExpanded}
        entries={entryNames}
        hotId={pointed ?? traced}
        onPoint={setPointed}
        onToggle={onToggle}
        onActivateStep={activateStep}
      />
      <div className="uv-machine-canvas" ref={canvas} data-testid="atlas-graph">
        {state.status === "pending" && (
          <div className="uv-loading" role="status">
            Laying out {what}…
          </div>
        )}
        {state.status === "done" && !state.result.ok && (
          <div className="uv-empty" role="alert">
            Unable to compile {what}:{" "}
            {state.result.errors.map((e) => e.message).join("; ")}
          </div>
        )}
        {diagram && (
          <>
            <div
              ref={setScene}
              className="uv-scaler uv-machine-scene"
              style={{ transform: camera.transform }}
              data-weight={weightBand(camera.scale)}
            >
              <AtlasMachineScene
                model={model}
                diagram={diagram}
                t={0}
                label={flowView ? "Factory flow" : "Workflow step graph"}
                query={query}
                panelHost={panelHost}
                onOpen={onOpen}
                pointed={pointed}
                onTrace={setTraced}
                work={work}
              />
              {!following && (
                <TaskRunMotion
                  summary={summary}
                  model={model}
                  diagram={diagram}
                  viewport={canvas}
                />
              )}
            </div>
            <ZoomWidget
              onZoomIn={camera.zoomIn}
              onZoomOut={camera.zoomOut}
              onFit={camera.fit}
            />
          </>
        )}
        {/* Top-left: the right side stays clear for the connections list
            and the Changes view. */}
        <div className="uv-machine-overlays" data-no-pan>
          <div className="uv-follow">
            {following ? (
              <FollowRun
                reveal={camera.reveal}
                model={model}
                summary={summary}
                scene={scene}
                diagram={diagram}
                onOpen={onOpen}
                onClose={() => setFollowing(false)}
              />
            ) : (
              <button
                type="button"
                className="ctl"
                onClick={() => setFollowing(true)}
              >
                Follow run
              </button>
            )}
          </div>
          {state.status === "done" && state.fallbackError && (
            <div className="uv-machine-warning" role="alert">
              Automatic layout failed. Showing a simplified layout.{" "}
              {state.fallbackError}{" "}
              <button type="button" className="ctl" onClick={retry}>
                Retry layout
              </button>
            </div>
          )}
        </div>
        <div className="uv-connections-host" ref={setPanelHost} data-no-pan />
      </div>
    </div>
  );
}
