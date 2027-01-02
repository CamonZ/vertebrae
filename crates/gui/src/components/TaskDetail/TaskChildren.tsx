import { useMemo } from "react";
import type { Task, TaskPlacement, TaskRun } from "../../bindings";
import { useTaskLocation } from "../../hooks/useTaskLocation";
import { useTaskPlacements } from "../../hooks/useTaskPlacements";
import type { ProjectTarget } from "../../query/projectTarget";
import { formatStepName } from "../../utils/formatStepName";
import { locationCrumb } from "../../utils/locationCrumb";
import { deriveHearthStateBreakdown } from "../../utils/runState";
import { taskLocationStepLabel, taskLocationWorkflowLabel } from "../../utils/taskLocation";
import { SectionGroup } from "../molecules/SectionGroup";
import { IdentityBadge } from "../shared/EntityId";
import { StateBreakdown } from "../shared/HearthPrimitives";
import { GroupLabel } from "./FieldLabel";
import { StaleNotice } from "./StaleNotice";
import { blockerOf } from "./placement";
import { needsOperator, summarizeWaits, waitReason } from "./runWait";

function TaskLocationText({ task, target }: { task: Task; target: ProjectTarget }) {
  const location = useTaskLocation(task, target);
  return (
    <span className="text-meta text-[var(--color-fg-mute)]">
      {locationCrumb(taskLocationWorkflowLabel(location), formatStepName(taskLocationStepLabel(location), "Unavailable"))}
    </span>
  );
}

/** Why a child's run cannot start, under its title. */
function ChildWait({ placement }: { placement: TaskPlacement }) {
  const blocker = blockerOf(placement);
  if (!blocker) return null;

  const color = needsOperator(blocker) ? "text-[var(--color-warn)]" : "text-[var(--color-fg-mute)]";
  return <span className={`block break-words text-meta ${color}`}>{waitReason(placement, blocker)}</span>;
}

interface ChildRowProps {
  child: Task;
  target: ProjectTarget;
  waiting: TaskPlacement | undefined;
  onTaskSelect?: ((taskId: string) => void) | undefined;
}

function ChildRow({ child, target, waiting, onTaskSelect }: ChildRowProps) {
  return (
    <button
      type="button"
      onClick={() => onTaskSelect?.(child.id)}
      className="flex w-full cursor-pointer items-baseline gap-2 rounded-[var(--radius-md)] px-2 py-1.5 text-left transition-colors hover:bg-[var(--color-bg-2)]"
      data-testid={`child-task-${child.id}`}
    >
      <IdentityBadge id={child.id} taskKey={child.key} kind="task" level={child.level} copyable={false} testId={`child-task-id-${child.id}`} />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-content text-[var(--color-fg-soft)]">{child.title}</span>
        {waiting && <ChildWait placement={waiting} />}
      </span>
      {!waiting && <span className="flex-shrink-0"><TaskLocationText task={child} target={target} /></span>}
    </button>
  );
}

interface TaskChildrenProps {
  tasks: Task[];
  activeRuns: ReadonlyMap<string, TaskRun>;
  target: ProjectTarget;
  onTaskSelect?: ((taskId: string) => void) | undefined;
}

/** A task's children, with the reason of each whose run cannot start. */
export function TaskChildren({ tasks, activeRuns, target, onTaskSelect }: TaskChildrenProps) {
  const breakdown = deriveHearthStateBreakdown(tasks, activeRuns);
  const hasMixedStates = Object.values(breakdown).filter((count) => count > 0).length > 1;

  const activeIds = useMemo(() => [...activeRuns.keys()].sort(), [activeRuns]);
  const placements = useTaskPlacements(activeIds);
  const waiting = (placements.data ?? []).filter(
    (placement) => activeRuns.has(placement.task_id) && blockerOf(placement)
  );
  const waits = summarizeWaits(waiting);

  return (
    <SectionGroup className="accordion" label={<GroupLabel count={tasks.length}>Children</GroupLabel>} defaultOpen testId="children-section" ariaLabel="Toggle Children section">
      {hasMixedStates && (
        <div className="pt-2" data-testid="task-detail-child-breakdown">
          <StateBreakdown {...breakdown} />
        </div>
      )}
      <p role="status" className="text-secondary text-[var(--color-fg-soft)] not-empty:pt-2">{waits}</p>
      {waits && <StaleNotice read={placements} />}
      <div className="space-y-1 py-2">
        {tasks.map((child) => (
          <ChildRow
            key={child.id}
            child={child}
            target={target}
            waiting={waiting.find(({ task_id }) => task_id === child.id)}
            onTaskSelect={onTaskSelect}
          />
        ))}
      </div>
    </SectionGroup>
  );
}
