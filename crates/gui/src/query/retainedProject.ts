import type { QueryClient } from "@tanstack/react-query";
import type { ProjectScope } from "../bindings";
import {
  belongsToCurrentConnection,
  isSelectedProject,
} from "../stores/projectSelection";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";

/** New account events can update an existing partition without allocating
 * data for every project that happens to send an event. */
export function retainedProject({
  scope,
}: {
  scope: ProjectScope;
}): ProjectScope | null {
  if (!belongsToCurrentConnection(scope)) return null;
  if (isSelectedProject(scope)) return scope;
  return queryClient
    .getQueryCache()
    .find({ queryKey: queryKeys.project(scope), exact: false })
    ? scope
    : null;
}

export function retainedProjectScopes(
  connectionId: string,
  client: QueryClient = queryClient
): ProjectScope[] {
  const projectIds = new Set<string>();

  for (const { queryKey } of client
    .getQueryCache()
    .findAll({ queryKey: queryKeys.connection(connectionId) })) {
    const projectId = queryKey[2];
    if (typeof projectId === "string") projectIds.add(projectId);
  }

  return Array.from(projectIds, (project_id) => ({
    connection_id: connectionId,
    project_id,
  }));
}
