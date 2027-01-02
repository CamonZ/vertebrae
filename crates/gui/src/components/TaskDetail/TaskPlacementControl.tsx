import { useRef, useState } from "react";
import type { Task, TaskPlacement } from "../../bindings";
import { useTaskPlacements } from "../../hooks/useTaskPlacements";
import { useNow } from "../../hooks/useWorktreePr";
import { TaskWorkLink } from "../Daemons/TaskWorkLink";
import { Button } from "../atoms/Button";
import { RequirementsDialog } from "../Requirements/RequirementsDialog";
import { AssignLocationsDialog } from "./AssignLocationsDialog";
import { RunWaitDetails } from "./RunWaitDetails";
import { StaleNotice } from "./StaleNotice";
import { eligibilityOf, launchBlockers, locationName, reportAges, requestedLabel, resolvedLabel, resolvedLocationId } from "./placement";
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

interface TaskRequirementsProps {
  task: Task;
  projectId: string;
  placement: TaskPlacement;
}

/** What the ticket needs beyond its project. */
function TaskRequirements({ task, projectId, placement }: TaskRequirementsProps) {
  const [editing, setEditing] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className={chipClassName(true)}
        title="Edit what this ticket needs from a machine"
        aria-haspopup="dialog"
        onClick={() => { setEditing(true); }}
      >
        Machine requirements…
      </button>

      {editing && (
        <RequirementsDialog
          projectId={projectId}
          ticket={{
            id: task.id,
            name: task.key ?? "this ticket",
            running: placement.has_active_run,
            decision: eligibilityOf(placement).text,
          }}
          onClose={() => {
            setEditing(false);
            trigger.current?.focus();
          }}
        />
      )}
    </>
  );
}

const AGE_REFRESH_MS = 15_000;

interface TaskPlacementControlProps {
  task: Task;
  subtasks: readonly Task[];
  allTasks: readonly Task[];
  onTaskSelect?: ((taskId: string) => void) | undefined;
}

/** The ages stay out of the live region, which would announce each of them. */
function PlacementBlock({ placement }: { placement: TaskPlacement }) {
  const now = useNow(AGE_REFRESH_MS);
  const { state, text } = eligibilityOf(placement);
  const ages = reportAges(placement, new Date(now));
  const blocked = state === "blocked" ? text : launchBlockers(placement);
  const runsAt = placement.active_run?.runs_at;

  return (
    <div className="px-2 text-secondary">
      {runsAt && <p className="text-[var(--color-fg-mute)]">Running at {locationName(runsAt)}</p>}
      <p role="status" className="text-[var(--color-warn)]">{blocked}</p>
      {ages && <p className="text-[var(--color-fg-mute)]">{ages}</p>}
    </div>
  );
}

/** Why the task's run has to wait or, without a waiting run, whether one could start. */
function StartState({ task, placement, allTasks, onTaskSelect }: Omit<TaskPlacementControlProps, "subtasks"> & { placement: TaskPlacement }) {
  const wait = placement.active_run?.wait;
  if (wait && wait.kind !== "none") {
    return <RunWaitDetails placement={placement} wait={wait} allTasks={allTasks} onTaskSelect={onTaskSelect} />;
  }
  return task.completed_at ? null : <PlacementBlock placement={placement} />;
}

/** Where the task is asked to run and where it is; opens the way to change both. */
export function TaskPlacementControl({ task, subtasks, allTasks, onTaskSelect }: TaskPlacementControlProps) {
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
        {task.project_id && <TaskRequirements task={task} projectId={task.project_id} placement={placement} />}
        <TaskWorkLink locationId={resolvedLocationId(placement)} projectId={task.project_id} taskId={task.id} />
      </div>

      <StartState task={task} placement={placement} allTasks={allTasks} onTaskSelect={onTaskSelect} />
      <div className="px-2"><StaleNotice read={read} /></div>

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
