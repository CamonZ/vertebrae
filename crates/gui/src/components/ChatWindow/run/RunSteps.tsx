import { useEffect, useMemo, useRef, type KeyboardEvent } from "react";
import type { ProjectScope, TaskRun } from "../../../bindings";
import type { AutomatedConversation } from "../../../chat/conversation";
import type { RunPlace } from "../../../chat/runNavigation";
import { useTask } from "../../../hooks";
import type { HistoryRead, RunHistory, StepVisit } from "../../../hooks/useRunHistory";
import { useTaskRuns } from "../../../hooks/useTaskRuns";
import { paneAttributes } from "../../../panes/paneAttributes";
import { listRow, onRowsKeyDown, rowToggleMark } from "../../../panes/rows";
import { formatDurationMs } from "../../../utils/formatDuration";
import { formatRelative } from "../../../utils/formatRelative";
import { runStatusLabel } from "../../../utils/runState";
import { Icon } from "../../atoms/Icon";
import { OverflowMenu } from "../../molecules/OverflowMenu";
import { CloseIcon } from "../../panels/PanelIcons";
import { formatEntityId } from "../../shared/EntityId";
import { RunChip } from "../../shared/HearthPrimitives";
import { hearthStepKind, hearthStepStyle } from "../../WorkflowPipeline/stepTypeStyling";
import type { VisitTranscript } from "./runThreads";
import { StepVisitDetails } from "./StepVisitDetails";
import { executionState, visitNames, type VisitName } from "./visitNames";
import "./runSteps.css";

interface RunStepsProps {
  id: string;
  conversation: AutomatedConversation;
  history: HistoryRead<RunHistory>;
  visitId: string | null;
  transcriptOf: (visitId: string) => VisitTranscript;
  onGo: (place: RunPlace) => void;
  onClose: () => void;
}

const runTime = (run: TaskRun) =>
  formatRelative(run.started_at ?? run.inserted_at);

const runTitle = (run: TaskRun) =>
  [formatEntityId(run.id, { kind: "task run" }), runStatusLabel(run.status), runTime(run)]
    .filter(Boolean)
    .join(" · ");

/** Chooses among the runs of the task this run belongs to. */
function RunPicker({
  conversation: { scope, taskId, runId },
  onGo,
}: Pick<RunStepsProps, "conversation" | "onGo">) {
  const { runs, error, refetch } = useTaskRuns(taskId, scope);

  if (error)
    return (
      <span role="alert">
        Could not load other runs.{" "}
        <button type="button" className="run-steps-link" onClick={refetch}>Retry</button>
      </span>
    );

  const shown = runs.find((run) => run.id === runId);
  const title = shown ? runTitle(shown) : formatEntityId(runId, { kind: "task run" });
  if (runs.length < 2) return <span className="run-steps-run">{title}</span>;

  return (
    <OverflowMenu
      label={`Choose a run, ${String(runs.length)} runs. Showing ${title}`}
      triggerTitle="Choose another run of this task"
      triggerClassName="run-steps-picker"
      align="start"
      testId="run-steps-runs"
      trigger={
        <>
          <span className="run-steps-run">{title}</span>
          <Icon size="xs"><path d="m6 9 6 6 6-6" /></Icon>
        </>
      }
      items={runs.map((run) => ({
        key: run.id,
        label: runTitle(run),
        checked: run.id === runId,
        onSelect: () => {
          if (run.id !== runId) onGo({ taskId, runId: run.id, visitId: null });
        },
      }))}
    />
  );
}

/** Opens a run that started this one, or that a step of this one started. */
function RelatedRun({
  run,
  visitId,
  relation,
  scope,
  onGo,
}: {
  run: TaskRun;
  visitId: string | null;
  relation: string;
  scope: ProjectScope;
  onGo: RunStepsProps["onGo"];
}) {
  const { task } = useTask(run.task_id, scope);
  const taskName = task?.title ?? formatEntityId(run.task_id, { taskKey: task?.key });

  return (
    <button
      type="button"
      {...listRow(run.id)}
      className="run-steps-row"
      data-testid="run-steps-related-run"
      title={`${relation}: ${taskName}`}
      onClick={() => { onGo({ taskId: run.task_id, runId: run.id, visitId }); }}
    >
      <span className="run-steps-relation">{relation}</span>
      <span className="run-steps-name">{taskName}</span>
      <RunChip status={run.status} force small />
    </button>
  );
}

function VisitRow({
  visit: { execution, childRuns },
  name,
  isOpen,
  onToggle,
}: {
  visit: StepVisit;
  name: VisitName | undefined;
  isOpen: boolean;
  onToggle: () => void;
}) {
  const { state, label } = executionState(execution);
  const notes = [
    name?.repeat,
    childRuns.length > 0 && `${String(childRuns.length)} ${childRuns.length === 1 ? "child" : "children"}`,
  ].filter(Boolean);
  const { fgVar } = hearthStepStyle(hearthStepKind(execution.step_type));
  const duration =
    execution.duration_ms === null ? null : formatDurationMs(execution.duration_ms);

  return (
    <button
      type="button"
      {...listRow(execution.id)}
      {...rowToggleMark}
      className="run-steps-row"
      data-testid="run-steps-visit"
      data-status={execution.status}
      aria-expanded={isOpen}
      aria-current={isOpen ? "true" : undefined}
      onClick={onToggle}
    >
      <span className="run-steps-kind" style={{ background: `var(${fgVar})` }} aria-hidden />
      <span className="run-steps-name" title={execution.step_name}>{execution.step_name}</span>
      {notes.length > 0 && <span className="run-steps-data">{notes.join(" · ")}</span>}
      <span className="run-steps-end">
        {execution.status === "completed" ? (
          <span className="run-steps-data" title={label}>
            <span className="sr-only">{label} </span>
            {duration ?? "✓"}
          </span>
        ) : (
          <RunChip state={state} label={label} force small />
        )}
      </span>
    </button>
  );
}

function Steps({
  history,
  conversation,
  visitId,
  transcriptOf,
  onGo,
}: Omit<RunStepsProps, "id" | "onClose" | "history"> & { history: RunHistory }) {
  const { visits, parentRun, otherChildRuns, run } = history;
  const { scope, taskId, runId } = conversation;
  const names = useMemo(
    () => visitNames(visits.map(({ execution }) => execution)),
    [visits]
  );
  const goToVisit = (id: string | null) => { onGo({ taskId, runId, visitId: id }); };

  return (
    <>
      {parentRun && (
        <RelatedRun
          run={parentRun}
          visitId={run.triggered_by_step_execution_id ?? null}
          relation="Started by"
          scope={scope}
          onGo={onGo}
        />
      )}
      {visits.length === 0 && <p role="status">No step has started yet.</p>}
      <ol>
        {visits.map((visit) => {
          const { id } = visit.execution;
          const isOpen = id === visitId;
          const name = names.get(id);

          return (
            <li key={id}>
              <VisitRow
                visit={visit}
                name={name}
                isOpen={isOpen}
                onToggle={() => { goToVisit(isOpen ? null : id); }}
              />
              {isOpen && (
                <div
                  className="run-steps-details"
                  role="region"
                  aria-label={[name?.step, name?.repeat].filter(Boolean).join(", ")}
                >
                  {visit.childRuns.map((child) => (
                    <RelatedRun key={child.id} run={child} visitId={null} relation="Child run" scope={scope} onGo={onGo} />
                  ))}
                  <StepVisitDetails
                    conversation={conversation}
                    visit={visit}
                    transcript={transcriptOf(id)}
                    visits={visits}
                    names={names}
                    onVisit={goToVisit}
                  />
                </div>
              )}
            </li>
          );
        })}
      </ol>
      {otherChildRuns.map((child) => (
        <RelatedRun key={child.id} run={child} visitId={null} relation="Child run" scope={scope} onGo={onGo} />
      ))}
    </>
  );
}

/** The runs of a task and every step visit of the one shown, floating over its transcript. */
export function RunSteps({ id, history, onClose, ...navigation }: RunStepsProps) {
  const { conversation, visitId, onGo } = navigation;
  const panelRef = useRef<HTMLElement>(null);

  // The button that opens the panel hands it the keyboard.
  useEffect(() => {
    if (document.activeElement?.getAttribute("aria-controls") === id)
      panelRef.current?.focus();
  }, [id]);

  // Keep the chosen step in sight when it was chosen from elsewhere.
  const isReady = history.status === "ready";
  useEffect(() => {
    if (!visitId || !isReady) return;
    panelRef.current
      ?.querySelector("[aria-current='true']")
      ?.scrollIntoView({ block: "nearest" });
  }, [visitId, isReady]);

  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (event.key === "Escape") {
      event.preventDefault();
      onClose();
      return;
    }
    onRowsKeyDown(event);
  };

  return (
    <section
      ref={panelRef}
      id={id}
      {...paneAttributes("run-steps", conversation.runId)}
      className="run-steps"
      aria-label="Runs and steps"
      data-testid="run-steps"
      data-owns-escape=""
      onKeyDown={onKeyDown}
    >
      <header>
        <RunPicker conversation={conversation} onGo={onGo} />
        <button type="button" className="hc-ctrl" aria-label="Close runs and steps" title="Close (Esc)" onClick={onClose}>
          <CloseIcon />
        </button>
      </header>
      <div className="run-steps-list">
        {history.status === "loading" && <p role="status">Loading the steps of this run…</p>}
        {history.status === "failed" && (
          <p role="alert">
            Could not load the steps of this run: {history.message}{" "}
            <button type="button" className="run-steps-link" onClick={history.retry}>Retry</button>
          </p>
        )}
        {history.status === "ready" && (
          <>
            {history.staleReason && (
              <p role="alert">
                These steps may be out of date: {history.staleReason}{" "}
                <button type="button" className="run-steps-link" onClick={history.retry}>Retry</button>
              </p>
            )}
            <Steps history={history.data} {...navigation} />
          </>
        )}
      </div>
    </section>
  );
}
