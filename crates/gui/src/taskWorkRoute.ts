import type { WorkspaceReadTarget } from "./bindings";

const pathOf = (locationId: string, projectId: string, taskId: string) =>
  `/daemons/locations/${locationId}/projects/${projectId}/tasks/${taskId}`;

export const TASK_WORK_ROUTE = pathOf(":locationId", ":projectId", ":taskId");

/** Where to see a task's changes and conversations as its location has them. */
export const taskWorkPath = ({ location_id, project_id, task_id }: WorkspaceReadTarget) =>
  pathOf(location_id, project_id, task_id);
