import { useEffect, useMemo, useRef, useState } from "react";
import type { JsonValue, PipelineSummary, PipelineWorkflow } from "../../bindings";
import { useUIStore } from "../../stores/uiStore";
import type { DiagramTimeline } from "../MachineDiagram/flow/compile";
import { weightBand } from "../MachineDiagram/weightBand";
import { AtlasMachineScene } from "./adapter/AtlasMachineScene";
import { entryLabels, handoffOrder, machineId } from "./adapter/buildMachineFlow";
import { TaskRunMotion } from "./adapter/TaskRunMotion";
import { partCenter } from "./adapter/taskRunMotionModel";
import { useAtlasMachineFlow } from "./adapter/useAtlasMachineFlow";
import { useAtlasWork } from "./adapter/useAtlasWork";
import { FollowRun } from "./FollowRun";
import { usePanZoom, type PanZoomBox, type PanZoomTransform } from "./hooks/usePanZoom";
import { WorkflowIndex } from "./WorkflowIndex";
import { ZoomWidget } from "./ZoomWidget";

const NO_ENTRIES: ReadonlySet<string> = new Set();

function regionBox(diagram: DiagramTimeline, workflowId: string): PanZoomBox | null {
  const region = diagram.regions.find((r) => r.id === machineId("region", workflowId));

  return region ? { x: region.x, y: region.y, w: region.width, h: region.height } : null;
}

interface Props {
  summary: PipelineSummary;
  workflows: readonly PipelineWorkflow[];
  routeConfigs: ReadonlyMap<string, JsonValue | null>;
  scope: string;
  query: string;
  cameraSnapshot?: { current: PanZoomTransform | null };
  onOpen: (workflowId: string) => void;
  entries?: ReadonlySet<string>;
}

export function ScopedMachineGraph(props: Props) {
  const [attempt, setAttempt] = useState(0);
  return <MachineGraph key={attempt} {...props} retry={() => { setAttempt((n) => n + 1); }} />;
}

function MachineGraph({
  summary, workflows, routeConfigs, scope, query, retry, cameraSnapshot, onOpen, entries,
}: Props & { retry: () => void }) {
  const canvasSummary = useMemo(() => ({ ...summary, workflows: [...workflows] }), [summary, workflows]);
  const model = useAtlasMachineFlow(canvasSummary, routeConfigs, scope, {
    context: summary,
    ...(entries !== undefined ? { entries } : {}),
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
    { min: 0.04, max: 2.4, ...(initialTransform !== undefined ? { initialTransform } : {}) },
  );
  const { settle, frame } = camera;
  const framedSpec = useRef<typeof model.spec | null>(null);
  const awaitingCentre = useRef<string | null>(null);

  useEffect(() => {
    if (cameraSnapshot) {
      cameraSnapshot.current = camera.userControlled ? { s: camera.scale, x: camera.x, y: camera.y } : null;
    }
  }, [cameraSnapshot, camera.scale, camera.x, camera.y, camera.userControlled]);

  useEffect(() => {
    if (!diagram || framedSpec.current === model.spec) return;
    framedSpec.current = model.spec;

    const awaited = awaitingCentre.current && regionBox(diagram, awaitingCentre.current);
    awaitingCentre.current = null;

    if (awaited) frame(awaited);
    else if (!camera.userControlled) settle();
  }, [diagram, model.spec, settle, frame, camera.userControlled]);

  const [following, setFollowing] = useState(false);
  const [scene, setScene] = useState<HTMLDivElement | null>(null);
  const [pointed, setPointed] = useState<string | null>(null);
  const [traced, setTraced] = useState<string | null>(null);
  const listed = useMemo(() => (entries ? handoffOrder(workflows, entries) : workflows), [workflows, entries]);
  const entryNames = useMemo(() => entryLabels(workflows, entries ?? NO_ENTRIES), [workflows, entries]);
  const what = entries ? "factory flow" : "step graph";

  const centreWorkflow = (workflowId: string) => {
    if (!diagram) {
      awaitingCentre.current = workflowId;
      return;
    }

    const box = regionBox(diagram, workflowId);
    if (box) frame(box);
  };

  const activateStep = (workflowId: string, stepId: string) => {
    const part = diagram?.parts.find((p) => p.id === machineId("step", workflowId, stepId));
    if (part) camera.reveal(...partCenter(part));

    useUIStore.getState().openStep(stepId, workflowId);
  };

  return (
    <div className="uv-machine-graph">
      <WorkflowIndex
        workflows={listed} entries={entryNames}
        hotId={pointed ?? traced} onPoint={setPointed}
        onActivateWorkflow={centreWorkflow} onActivateStep={activateStep}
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
                model={model} diagram={diagram} t={0} label={entries ? "Factory flow" : "Workflow step graph"}
                query={query} panelHost={panelHost} pointed={pointed} onTrace={setTraced} work={work}
                onOpen={onOpen}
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
