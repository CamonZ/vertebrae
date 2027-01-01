import { Link, useLocation } from "react-router-dom";
import type { WorkspaceReadTarget } from "../../bindings";
import type { ReadingPosition } from "../../chat/runNavigation";
import { taskWorkPath } from "../../taskWorkRoute";
import { rememberPlace, workPageState } from "../../utils/workReturn";

interface TaskWorkLinkProps {
  locationId: string | null | undefined;
  projectId: string | null | undefined;
  taskId: string;
  /** Where the reader is in the run's transcript, for a link beside it. */
  reading?: () => ReadingPosition;
}

/** Opens a task's changes and conversations as its location has them; nothing while it has no location. */
export function TaskWorkLink({ locationId, projectId, taskId, ...rest }: TaskWorkLinkProps) {
  if (!locationId || !projectId) return null;

  return <WorkLink target={{ location_id: locationId, project_id: projectId, task_id: taskId }} {...rest} />;
}

function WorkLink({ target, reading }: { target: WorkspaceReadTarget } & Pick<TaskWorkLinkProps, "reading">) {
  const { key } = useLocation();

  return (
    <Link
      className="task-work-link"
      to={taskWorkPath(target)}
      state={workPageState(key)}
      // On the same page too, so that Back returns to the entry being left.
      replace={false}
      title="See this task's changes and conversations at its location"
      onClick={() => { rememberPlace(key, reading?.()); }}
    >
      View work
    </Link>
  );
}
