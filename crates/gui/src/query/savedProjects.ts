import { retainedProjectScopes } from "./retainedProject";
import { queryClient } from "./queryClient";
import { normalizeProjectPath } from "../utils/localChatPersistence";
import type { ProjectScope, SavedProject } from "../bindings";
import { queryOptions, type QueryClient } from "@tanstack/react-query";
import { commands } from "../bindings";
import { unwrapCommand } from "./commandResult";
import { queryKeys } from "./queryKeys";

export type ConversationProjectScopeResolution =
  | { kind: "loading" }
  | { kind: "project"; scope: ProjectScope }
  | { kind: "unavailable" };

export function savedProjectsOptions(connectionId: string | null) {
  return queryOptions({
    queryKey: queryKeys.savedProjects(connectionId),
    queryFn: () => unwrapCommand(commands.getProjects()),
  });
}

export function findProjectIdForPath(
  path: string | null | undefined,
  projects: readonly SavedProject[] | undefined
): string | null {
  const normalized = normalizeProjectPath(path);
  if (!normalized || !projects) return null;

  const matched = projects.find(
    (project) => normalizeProjectPath(project.path) === normalized
  );

  return matched?.project_id ?? null;
}

export function projectIdLookupByPath(
  connectionId: string | undefined,
  scopes: ProjectScope[],
  client: QueryClient = queryClient
) {
  const byPath = new Map<string, string>();

  function add(path: string, id: string) {
    const normalized = normalizeProjectPath(path);
    if (normalized) byPath.set(normalized, id);
  }

  const projects = client.getQueryData<SavedProject[]>(
    queryKeys.savedProjects(connectionId ?? null)
  );
  for (const project of projects ?? []) add(project.path, project.project_id);

  for (const scope of scopes) {
    const current = client.getQueryData<{ path: string }>(
      queryKeys.currentProject(scope)
    );
    if (current?.path) add(current.path, scope.project_id);
  }

  return (path: string) => byPath.get(normalizeProjectPath(path) ?? "");
}

export function resolveConversationProjectScope(input: {
  projectPath: string | null | undefined;
  connectionId: string | null;
  savedProjects: readonly SavedProject[] | undefined;
  savedProjectsStatus: "pending" | "success" | "error";
  cachedProjectId?: string | null | undefined;
}): ConversationProjectScopeResolution {
  const normalized = normalizeProjectPath(input.projectPath);
  if (!normalized || !input.connectionId) {
    return { kind: "unavailable" };
  }

  const projectId =
    findProjectIdForPath(normalized, input.savedProjects) ??
    input.cachedProjectId ??
    null;

  if (projectId) {
    return {
      kind: "project",
      scope: {
        connection_id: input.connectionId,
        project_id: projectId,
      },
    };
  }

  if (input.savedProjectsStatus === "pending") {
    return { kind: "loading" };
  }

  return { kind: "unavailable" };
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
