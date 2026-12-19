import { useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import type { PipelineSummary, PipelineWorkflow, StepExecution, TaskRun } from "../../bindings";
import { useHistoryRuns } from "../../hooks/useHistoryRuns";
import { useRunTrace } from "../../hooks/useRunTrace";
import { formatDurationMs } from "../../utils/formatDuration";
import { runStatusLabel } from "../../utils/runState";
import type { DiagramTimeline } from "../MachineDiagram/flow/compile";
import { Dropdown } from "../molecules/Dropdown";
import { SearchInput } from "../molecules/SearchInput";
import { machineId, type AtlasMachineFlow } from "./adapter/buildMachineFlow";
import { partCenter } from "./adapter/taskRunMotionModel";
import { FollowRunMarker } from "./FollowRunMarker";
import { FOLLOW_STATE_LABEL, followState } from "./followState";

interface Props {
  reveal: (x: number, y: number) => void;
  summary: PipelineSummary;
  model: AtlasMachineFlow;
  diagram: DiagramTimeline | null;
  scene: HTMLElement | null;
  onOpen?: (workflowId: string) => void;
}

const REPLAY_DELAY_MS = 1200;

function stepPartId(workflow: PipelineWorkflow | undefined, execution: StepExecution | undefined): string | undefined {
  if (!workflow || !execution) return undefined;
  const matches = workflow.workflow_steps.filter((s) => s.name === execution.step_name);
  const only = matches.length === 1 ? matches.at(0) : undefined;
  return only ? machineId("step", workflow.id, only.id) : undefined;
}

function useAttemptPlayback(executions: StepExecution[]) {
  const [selectedAttempt, setSelectedAttempt] = useState<string | number | null>(null);
  const selectedIndex = typeof selectedAttempt === "string"
    ? executions.findIndex((e) => e.id === selectedAttempt)
    : selectedAttempt;
  const selectAttempt = (i: number | null) => {
    setSelectedAttempt(i === null ? null : (executions.at(i)?.id ?? i));
  };
  const index = Math.max(0, Math.min(selectedIndex ?? executions.length - 1, executions.length - 1));
  const [replay, setReplay] = useState(false);

  useEffect(() => {
    if (!replay) return;
    if (index >= executions.length - 1) { setReplay(false); return; }
    const next = executions.at(index + 1);
    const timer = setTimeout(() => { setSelectedAttempt(next?.id ?? index + 1); }, REPLAY_DELAY_MS);
    return () => { clearTimeout(timer); };
  }, [replay, index, executions]);

  return {
    index,
    replay,
    seek: (i: number | null) => { setReplay(false); selectAttempt(i); },
    toggleReplay: () => {
      if (!replay && index === executions.length - 1) selectAttempt(0);
      setReplay(!replay);
    },
    followingLatest: selectedAttempt === null,
  };
}

function AttemptStatus({
  workflow, execution, run, currentStep, index, count, replay, followingLatest, seek, toggleReplay,
}: {
  workflow: PipelineWorkflow | undefined;
  execution: StepExecution;
  run: TaskRun;
  currentStep: string | undefined;
  index: number;
  count: number;
  replay: boolean;
  followingLatest: boolean;
  seek: (i: number | null) => void;
  toggleReplay: () => void;
}) {
  const state = followState(execution, run);
  return (
    <>
      <label className="uv-follow-attempt">
        Attempt {index + 1} of {count}
        <input aria-label="Recorded attempt" type="range" min="0" max={count - 1} value={index} onChange={(e) => { seek(e.target.valueAsNumber); }} />
      </label>
      <button type="button" className="ctl" disabled={count < 2} onClick={toggleReplay}>
        {replay ? "Pause replay" : "Replay"}
      </button>
      <button type="button" className="ctl" onClick={() => { seek(null); }} disabled={followingLatest}>Latest</button>
      <span role="status" className="uv-follow-status">
        {workflow?.name} · {execution.step_name} · {FOLLOW_STATE_LABEL[state]}
        {execution.duration_ms != null && ` · ${formatDurationMs(execution.duration_ms)}`}
        {!currentStep && " · Step not on the canvas"}
      </span>
    </>
  );
}

function RecordedAttempts({ run, model, summary, diagram, scene, onOpen, reveal }: Props & { run: TaskRun }) {
  const trace = useRunTrace(run.task_id, run.id, { includeExecutionLogs: false });
  const executions = useMemo(
    () =>
      trace.stepExecutions
        .filter((e) => !e.task_run_id || e.task_run_id === run.id)
        .sort((a, b) => (Date.parse(a.started_at) || 0) - (Date.parse(b.started_at) || 0)),
    [trace.stepExecutions, run.id],
  );
  const playback = useAttemptPlayback(executions);
  const execution = executions.at(playback.index);
  const workflow = execution ? summary.workflows.find((w) => w.id === execution.workflow_id) : undefined;
  const currentStep = stepPartId(workflow, execution);

  useEffect(() => {
    if (workflow && currentStep && !model.kinds.has(currentStep)) onOpen?.(workflow.id);
  }, [workflow, currentStep, model.kinds, onOpen]);

  const part = diagram?.parts.find((c) => c.id === currentStep);
  const prev = playback.index > 0 ? executions.at(playback.index - 1) : undefined;
  const prevWf = prev ? summary.workflows.find((w) => w.id === prev.workflow_id) : undefined;
  const previousStep = stepPartId(prevWf, prev);
  const handoffOrigin = prev && workflow && prev.workflow_id !== workflow.id ? machineId("workflow", prev.workflow_id) : undefined;

  useEffect(() => { if (part) reveal(...partCenter(part)); }, [part, reveal]);

  if (trace.isLoading) return <span role="status">Loading attempts…</span>;
  if (trace.error) return <button type="button" onClick={trace.refetch}>Retry loading attempts</button>;
  if (!execution) return <span role="status">No recorded attempts · {runStatusLabel(run.status)}</span>;

  const state = followState(execution, run);
  return (
    <>
      <AttemptStatus
        workflow={workflow} execution={execution} run={run} currentStep={currentStep}
        index={playback.index} count={executions.length} replay={playback.replay}
        followingLatest={playback.followingLatest} seek={playback.seek} toggleReplay={playback.toggleReplay}
      />
      {scene && diagram && part && createPortal(
        <FollowRunMarker
          key={execution.id ?? playback.index} diagram={diagram} part={part}
          {...(previousStep !== undefined ? { previousStep } : {})}
          {...(handoffOrigin !== undefined ? { handoffOrigin } : {})}
          runId={run.id} state={state}
        />,
        scene,
      )}
    </>
  );
}

export function FollowRun(props: Props & { onClose: () => void }) {
  const [search, setSearch] = useState("");
  const [picked, setPicked] = useState<TaskRun | null>(null);
  const history = useHistoryRuns({ enabled: true, showCompleted: true, searchQuery: search });
  const run = history.rows.find((r) => r.id === picked?.id)?.run ?? picked;
  const options = history.rows.map((r) => ({
    value: r.id,
    label: `${history.tasksById.get(r.taskId)?.title ?? "Untitled task"} · ${r.id.slice(0, 8)} · ${runStatusLabel(r.run.status)}`,
  }));
  if (picked && !history.rows.some((r) => r.id === picked.id)) options.unshift({ value: picked.id, label: picked.id.slice(0, 8) });
  const placeholder = history.isLoading ? "Loading runs…" : "Select a run";

  return (
    <div className="uv-follow-controls">
      <SearchInput value={search} onChange={setSearch} placeholder="Find a run…" />
      <Dropdown
        aria-label="Follow run" value={picked?.id ?? ""}
        options={[{ value: "", label: placeholder }, ...options]}
        onChange={(id) => { setPicked(history.rows.find((r) => r.id === id)?.run ?? null); }}
      />
      {history.hasMore && <button type="button" className="ctl" onClick={history.loadMore} disabled={history.loadingMore}>Load more runs</button>}
      {history.isError && <button type="button" className="ctl" onClick={history.retry}>Retry loading runs</button>}
      {run && <RecordedAttempts key={run.id} {...props} run={run} />}
      <button type="button" className="ctl" aria-label="Close follow run" onClick={props.onClose}>Close</button>
    </div>
  );
}
