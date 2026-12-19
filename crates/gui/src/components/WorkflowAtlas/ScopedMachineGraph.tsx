import { useEffect, useMemo, useRef, useState } from "react";
import type { JsonValue, PipelineSummary, PipelineWorkflow } from "../../bindings";
import { useUIStore } from "../../stores/uiStore";
import { weightBand } from "../MachineDiagram/weightBand";
import { AtlasMachineScene } from "./adapter/AtlasMachineScene";
import { entryLabels, handoffOrder, type FlowViewOptions } from "./adapter/buildMachineFlow";
import { TaskRunMotion } from "./adapter/TaskRunMotion";
import { useAtlasMachineFlow } from "./adapter/useAtlasMachineFlow";
import { useAtlasWork } from "./adapter/useAtlasWork";
import { FollowRun } from "./FollowRun";
import { usePanZoom, type PanZoomTransform } from "./hooks/usePanZoom";
import { WorkflowIndex } from "./WorkflowIndex";
import { ZoomWidget } from "./ZoomWidget";

const NO_ENTRIES: ReadonlySet<string> = new Set();

interface Props {
  summary: PipelineSummary;
  workflows: readonly PipelineWorkflow[];
  routeConfigs: ReadonlyMap<string, JsonValue | null>;
  scope: string;
  query: string;
  cameraSnapshot?: { current: PanZoomTransform | null };
  onOpen?: (workflowId: string) => void;
  flowView?: FlowViewOptions;
  onToggle?: (workflowId: string) => void;
}

export function ScopedMachineGraph(props: Props) {
  const [attempt, setAttempt] = useState(0);
  return <MachineGraph key={attempt} {...props} retry={() => { setAttempt((n) => n + 1); }} />;
}

function MachineGraph({
  summary, workflows, routeConfigs, scope, query, retry, cameraSnapshot, onOpen, flowView, onToggle,
}: Props & { retry: () => void }) {
  const canvasSummary = useMemo(() => ({ ...summary, workflows: [...workflows] }), [summary, workflows]);
  const model = useAtlasMachineFlow(canvasSummary, routeConfigs, scope, {
    context: summary,
    ...(flowView !== undefined ? { flowView } : {}),
  });
  const work = useAtlasWork(model);
  const state = model.layout;
  const diagram = state.status === "done" && state.result.ok ? (state.result.flow.arrangements[0] ?? null) : null;
  const canvas = useRef<HTMLDivElement>(null);
  const [panelHost, setPanelHost] = useState<HTMLDivElement | null>(null);
  const initialTransform = cameraSnapshot?.current ?? undefined;
  const camera = usePanZoom(
    canvas,
    { w: diagram?.width ?? 0, h: diagram?.height ?? 0 },
    { min: 0.04, max: 2.4, pad: 220, ...(initialTransform !== undefined ? { initialTransform } : {}) },
  );
  const { fit } = camera;

  useEffect(() => {
    if (cameraSnapshot) {
      cameraSnapshot.current = camera.userControlled ? { s: camera.scale, x: camera.x, y: camera.y } : null;
    }
  }, [cameraSnapshot, camera.scale, camera.x, camera.y, camera.userControlled]);

  useEffect(() => {
    if (diagram && !camera.userControlled) fit();
  }, [diagram, fit, camera.userControlled]);

  const [following, setFollowing] = useState(false);
  const [scene, setScene] = useState<HTMLDivElement | null>(null);
  const [pointed, setPointed] = useState<string | null>(null);
  const [traced, setTraced] = useState<string | null>(null);
  const entries = flowView?.entries ?? NO_ENTRIES;
  const listed = useMemo(() => (flowView ? handoffOrder(workflows, entries) : workflows), [flowView, workflows, entries]);
  const entryNames = useMemo(() => entryLabels(workflows, entries), [workflows, entries]);
  const isExpanded = (id: string) => !flowView || flowView.expanded.has(id);
  const what = flowView ? "factory flow" : "step graph";
  const activateStep = (workflowId: string, stepId: string) => {
    if (!isExpanded(workflowId)) onOpen?.(workflowId);
    useUIStore.getState().openStep(stepId, workflowId);
  };

  return (
    <div className="uv-machine-graph">
      <WorkflowIndex
        workflows={listed} isExpanded={isExpanded} entries={entryNames}
        hotId={pointed ?? traced} onPoint={setPointed} onActivateStep={activateStep}
        {...(onToggle !== undefined ? { onToggle } : {})}
      />
      <div className="uv-machine-canvas" ref={canvas} data-testid="atlas-graph">
        {state.status === "pending" && <div className="uv-loading" role="status">Laying out {what}…</div>}
        {state.status === "done" && !state.result.ok && (
          <div className="uv-empty" role="alert">Unable to compile {what}: {state.result.errors.map((e) => e.message).join("; ")}</div>
        )}
        {diagram && (
          <>
            <div ref={setScene} className="uv-scaler uv-machine-scene" style={{ transform: camera.transform }} data-weight={weightBand(camera.scale)}>
              <AtlasMachineScene
                model={model} diagram={diagram} t={0} label={flowView ? "Factory flow" : "Workflow step graph"}
                query={query} panelHost={panelHost} pointed={pointed} onTrace={setTraced} work={work}
                {...(onOpen !== undefined ? { onOpen } : {})}
              />
              {!following && <TaskRunMotion summary={summary} model={model} diagram={diagram} viewport={canvas} />}
            </div>
            <ZoomWidget onZoomIn={camera.zoomIn} onZoomOut={camera.zoomOut} onFit={camera.fit} />
          </>
        )}
        <div className="uv-machine-overlays" data-no-pan>
          <div className="uv-follow">
            {following ? (
              <FollowRun
                reveal={camera.reveal} model={model} summary={summary} scene={scene} diagram={diagram}
                {...(onOpen !== undefined ? { onOpen } : {})}
                onClose={() => { setFollowing(false); }}
              />
            ) : (
              <button type="button" className="ctl" onClick={() => { setFollowing(true); }}>Follow run</button>
            )}
          </div>
          {state.status === "done" && state.fallbackError && (
            <div className="uv-machine-warning" role="alert">
              Automatic layout failed. Showing a simplified layout. {state.fallbackError}{" "}
              <button type="button" className="ctl" onClick={retry}>Retry layout</button>
            </div>
          )}
        </div>
        <div className="uv-connections-host" ref={setPanelHost} data-no-pan />
      </div>
    </div>
  );
}
