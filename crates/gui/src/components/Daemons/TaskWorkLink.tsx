import { Link } from "react-router-dom";
import { taskWorkPath } from "../../taskWorkRoute";

/** Opens a task's changes and conversations as its location has them; nothing while it has no location. */
export function TaskWorkLink({
  locationId,
  projectId,
  taskId,
}: {
  locationId: string | null | undefined;
  projectId: string | null | undefined;
  taskId: string;
}) {
  if (!locationId || !projectId) return null;
  return (
    <Link
      className="task-work-link"
      to={taskWorkPath({ location_id: locationId, project_id: projectId, task_id: taskId })}
      state={{ chatIntent: "show-page" }}
      title="See this task's changes and conversations at its location"
    >
      View work
    </Link>
  );
}
