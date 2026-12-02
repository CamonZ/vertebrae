import { useEffect, useMemo, useState } from "react";
import { createPortal } from "react-dom";
import type {
  PipelineSummary,
  PipelineWorkflow,
  StepExecution,
  TaskRun,
} from "../../bindings";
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
import { followState, FOLLOW_STATE_LABEL } from "./followState";

interface Props {
  reveal: (x: number, y: number) => void;
  summary: PipelineSummary;
  model: AtlasMachineFlow;
  diagram: DiagramTimeline | null;
  scene: HTMLElement | null;
  /** Expands a workflow onto the canvas when the followed step is outside it. */
  onOpen?: (workflowId: string) => void;
}

/**
 * The part a recorded attempt ran on. Recorded exception to the settled
 * "step names never drive logic" decision: `StepExecution` carries no
 * workflow step id, so the name is the only join, and a name shared by two
 * steps of the workflow identifies neither.
 */
function stepPartId(
  workflow: PipelineWorkflow | undefined,
  execution: StepExecution | undefined
) {
  if (!workflow || !execution) return;
  const matches = workflow.workflow_steps.filter(
    (step) => step.name === execution.step_name
  );
  if (matches.length === 1)
    return machineId("step", workflow.id, matches[0].id);
}

const REPLAY_DELAY_MS = 1200;

function useAttemptPlayback(executions: StepExecution[]) {
  const [selectedAttempt, setSelectedAttempt] = useState<
    string | number | null
  >(null);
  // Keep selection attached to its execution as live history grows. Older records
  // can lack an ID, so those selections use their position in the trace.
  const selectedIndex =
    typeof selectedAttempt === "string"
      ? executions.findIndex((e) => e.id === selectedAttempt)
      : selectedAttempt;
  const selectAttempt = (index: number | null) =>
    setSelectedAttempt(
      index === null ? null : (executions[index]?.id ?? index)
    );
  const index = Math.max(
    0,
    Math.min(selectedIndex ?? executions.length - 1, executions.length - 1)
  );
  const [replay, setReplay] = useState(false);
  useEffect(() => {
    if (!replay) return;
    if (index >= executions.length - 1) {
      setReplay(false);
      return;
    }
    const next = executions[index + 1];
    const timer = setTimeout(
      () => setSelectedAttempt(next.id ?? index + 1),
      REPLAY_DELAY_MS
    );
    return () => clearTimeout(timer);
  }, [replay, index, executions]);
  return {
    index,
    replay,
    seek: (index: number | null) => {
      setReplay(false);
      selectAttempt(index);
    },
    toggleReplay: () => {
      if (!replay && index === executions.length - 1) selectAttempt(0);
      setReplay(!replay);
    },
    followingLatest: selectedAttempt === null,
  };
}

function RecordedAttempts({
  run,
  model,
  summary,
  diagram,
  scene,
  onOpen,
  reveal,
}: Props & { run: TaskRun }) {
  const trace = useRunTrace(run.task_id, run.id, {
    includeExecutionLogs: false,
  });
  const executions = useMemo(
    () =>
      trace.stepExecutions
        .filter(
          (execution) =>
            !execution.task_run_id || execution.task_run_id === run.id
        )
        .sort(
          (a, b) =>
            (Date.parse(a.started_at ?? "") || 0) -
            (Date.parse(b.started_at ?? "") || 0)
        ),
    [trace.stepExecutions, run.id]
  );
  const { index, replay, seek, toggleReplay, followingLatest } =
    useAttemptPlayback(executions);
  const execution = executions[index];
  const workflow = summary.workflows.find(
    (w) => w.id === execution?.workflow_id
  );
  const currentStep = stepPartId(workflow, execution);
  // A step outside the canvas brings its workflow onto it.
  useEffect(() => {
    if (workflow && currentStep && !model.kinds.has(currentStep))
      onOpen?.(workflow.id);
  }, [workflow, currentStep, model.kinds, onOpen]);
  const part = diagram?.parts.find((candidate) => candidate.id === currentStep);
  const previousAttempt = executions[index - 1];
  const previousWorkflow = summary.workflows.find(
    (candidate) => candidate.id === previousAttempt?.workflow_id
  );
  const previousStep = stepPartId(previousWorkflow, previousAttempt);
  const handoffOrigin =
    previousAttempt?.workflow_id &&
    workflow &&
    previousAttempt.workflow_id !== workflow.id
      ? machineId("workflow", previousAttempt.workflow_id)
      : undefined;
  useEffect(() => {
    if (part) reveal(...partCenter(part));
  }, [part, reveal]);

  if (trace.isLoading) return <span role="status">Loading attempts…</span>;
  if (trace.error)
    return (
      <button type="button" onClick={trace.refetch}>
        Retry loading attempts
      </button>
    );
  if (!execution)
    return (
      <span role="status">
        No recorded attempts · {runStatusLabel(run.status)}
      </span>
    );
  const state = followState(execution, run);
  return (
    <>
      <label className="uv-follow-attempt">
        Attempt {index + 1} of {executions.length}
        <input
          aria-label="Recorded attempt"
          type="range"
          min="0"
          max={executions.length - 1}
          value={index}
          onChange={(event) => seek(event.target.valueAsNumber)}
        />
      </label>
      <button
        type="button"
        className="ctl"
        disabled={executions.length < 2}
        onClick={toggleReplay}
      >
        {replay ? "Pause replay" : "Replay"}
      </button>
      <button
        type="button"
        className="ctl"
        onClick={() => seek(null)}
        disabled={followingLatest}
      >
        Latest
      </button>
      <span role="status" className="uv-follow-status">
        {workflow?.name} · {execution.step_name} · {FOLLOW_STATE_LABEL[state]}
        {execution.duration_ms != null &&
          ` · ${formatDurationMs(execution.duration_ms)}`}
        {!currentStep && " · Step not on the canvas"}
      </span>
      {scene &&
        diagram &&
        part &&
        createPortal(
          <FollowRunMarker
            key={execution.id ?? index}
            diagram={diagram}
            part={part}
            previousStep={previousStep}
            handoffOrigin={handoffOrigin}
            runId={run.id}
            state={state}
          />,
          scene
        )}
    </>
  );
}

/** Picks a TaskRun and traces its recorded attempts across the canvas. */
export function FollowRun(props: Props & { onClose: () => void }) {
  const [search, setSearch] = useState("");
  // The picked run stays followed when a new search no longer lists it; a
  // listed row supplies its live status.
  const [picked, setPicked] = useState<TaskRun | null>(null);
  const history = useHistoryRuns({
    enabled: true,
    showCompleted: true,
    searchQuery: search,
  });
  const run = history.rows.find((row) => row.id === picked?.id)?.run ?? picked;
  const options = history.rows.map((row) => ({
    value: row.id,
    label: `${history.tasksById.get(row.taskId)?.title ?? "Untitled task"} · ${row.id.slice(0, 8)} · ${runStatusLabel(row.run.status)}`,
  }));
  if (picked && !history.rows.some((row) => row.id === picked.id))
    options.unshift({ value: picked.id, label: picked.id.slice(0, 8) });
  return (
    <div className="uv-follow-controls">
      <SearchInput
        value={search}
        onChange={setSearch}
        placeholder="Find a run…"
      />
      <Dropdown
        aria-label="Follow run"
        value={picked?.id ?? ""}
        options={[
          {
            value: "",
            label: history.isLoading ? "Loading runs…" : "Select a run",
          },
          ...options,
        ]}
        onChange={(id) =>
          setPicked(history.rows.find((row) => row.id === id)?.run ?? null)
        }
      />
      {history.hasMore && (
        <button
          type="button"
          className="ctl"
          onClick={history.loadMore}
          disabled={history.loadingMore}
        >
          Load more runs
        </button>
      )}
      {history.isError && (
        <button type="button" className="ctl" onClick={history.retry}>
          Retry loading runs
        </button>
      )}
      {run && <RecordedAttempts key={run.id} {...props} run={run} />}
      <button
        type="button"
        className="ctl"
        aria-label="Close follow run"
        onClick={props.onClose}
      >
        Close
      </button>
    </div>
  );
}
