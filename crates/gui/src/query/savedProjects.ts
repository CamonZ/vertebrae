import { retainedProjectScopes } from "./retainedProject";
import { queryClient } from "./queryClient";
import { normalizeProjectPath } from "../utils/localChatPersistence";
import type { ProjectScope, SavedProject } from "../bindings";
import { queryOptions } from "@tanstack/react-query";
import { commands } from "../bindings";
import { unwrapCommand } from "./commandResult";
import { queryKeys } from "./queryKeys";

export function savedProjectsOptions(connectionId: string | null) {
  return queryOptions({
    queryKey: queryKeys.savedProjects(connectionId),
    queryFn: () => unwrapCommand(commands.getProjects()),
  });
}

export function projectIdLookupByPath(
  connectionId: string | undefined,
  scopes: ProjectScope[]
) {
  const byPath = new Map<string, string>();
  function add(path: string, id: string) {
    const normalized = normalizeProjectPath(path);
    if (normalized) byPath.set(normalized, id);
  }
  const projects = queryClient.getQueryData<SavedProject[]>(
    queryKeys.savedProjects(connectionId ?? null)
  );
  for (const project of projects ?? []) add(project.path, project.project_id);
  for (const scope of scopes) {
    const current = queryClient.getQueryData<{ path: string }>(
      queryKeys.currentProject(scope)
    );
    if (current?.path) add(current.path, scope.project_id);
  }
  return (path: string) => byPath.get(normalizeProjectPath(path) ?? "");
}

export async function scopeForProjectPath(
  selected: ProjectScope,
  path: string
): Promise<ProjectScope> {
  const connection = selected.connection_id;
  const cachedId = projectIdLookupByPath(
    connection,
    retainedProjectScopes(connection)
  )(path);
  if (cachedId) return { ...selected, project_id: cachedId };
  const normalized = normalizeProjectPath(path);
  const projects = await queryClient.fetchQuery({
    ...savedProjectsOptions(connection),
    staleTime: 0,
  });
  const project =
    normalized &&
    projects.find(
      (project) => normalizeProjectPath(project.path) === normalized
    );
  if (!project)
    throw new Error("Could not find the project for this conversation.");
  return { ...selected, project_id: project.project_id };
}
