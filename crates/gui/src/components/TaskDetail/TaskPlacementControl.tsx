import { useRef, useState } from "react";
import type { Task, TaskPlacement } from "../../bindings";
import { useTaskPlacements } from "../../hooks/useTaskPlacements";
import { TaskWorkLink } from "../Daemons/TaskWorkLink";
import { Button } from "../atoms/Button";
import { AssignLocationsDialog } from "./AssignLocationsDialog";
import { eligibilityOf, requestedLabel, resolvedLabel, resolvedLocationId } from "./placement";
import { chipClassName } from "./taskProperties";
import { ChipFace } from "./TaskPropertyRow";

function LocationIcon() {
  return (
    <svg className="h-3.5 w-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round">
      <rect x="3" y="4" width="18" height="12" rx="2" />
      <path d="M8 20h8M12 16v4" />
    </svg>
  );
}

function placementLabel(placement: TaskPlacement): string {
  const requested = requestedLabel(placement);
  const wanted = placement.requested.kind === "automatic" ? "Automatic location" : `Only ${requested}`;
  const resolved = resolvedLabel(placement);
  return resolved ? `${wanted}, assigned to ${resolved}` : wanted;
}

interface TaskPlacementControlProps {
  task: Task;
  subtasks: readonly Task[];
  allTasks: readonly Task[];
}

/** Where the task is asked to run and where it is; opens the way to change both. */
export function TaskPlacementControl({ task, subtasks, allTasks }: TaskPlacementControlProps) {
  const read = useTaskPlacements([task.id]);
  const [assigning, setAssigning] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);

  const placement = read.data?.find(({ task_id }) => task_id === task.id);
  if (!placement || !read.connectionId) {
    if (!read.error || read.errorKind === "no_backend" || read.errorKind === "locations_unsupported") return null;
    return (
      <p role="alert" className="text-secondary text-[var(--color-err)]">
        The location could not be read. {read.error}{" "}
        <Button size="sm" variant="ghost" onClick={read.refetch}>Retry</Button>
      </p>
    );
  }

  const eligibility = eligibilityOf(placement);
  const label = placementLabel(placement);

  return (
    <div className="-mx-2" data-testid="task-placement">
      <div className="flex flex-wrap items-center">
        <button
          ref={trigger}
          type="button"
          className={chipClassName(false)}
          title="Assign locations"
          aria-label={`Location: ${label}`}
          aria-haspopup="dialog"
          onClick={() => { setAssigning(true); }}
        >
          <ChipFace icon={<LocationIcon />} chip={{ text: label }} />
        </button>
        <TaskWorkLink locationId={resolvedLocationId(placement)} projectId={task.project_id} taskId={task.id} />
      </div>

      {eligibility.state === "blocked" && !task.completed_at && (
        <p className="px-2 text-secondary text-[var(--color-warn)]">{eligibility.text}</p>
      )}

      {assigning && (
        <AssignLocationsDialog
          task={task}
          subtasks={subtasks.filter((each) => !each.completed_at && !each.archived)}
          allTasks={allTasks}
          connectionId={read.connectionId}
          onClose={() => {
            setAssigning(false);
            trigger.current?.focus();
          }}
        />
      )}
    </div>
  );
}
