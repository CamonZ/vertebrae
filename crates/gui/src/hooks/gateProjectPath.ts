import { commands } from "../bindings";
import { getConnectionGeneration, getSelectedProjectScope } from "../stores/projectSelection";
import { normalizeProjectPath } from "../utils/localChatCatalog";

interface GateProjectsRead {
  projects: { project_id: string | null; path: string }[];
  error: string | null;
}

export type ProjectPathLookup =
  | { ok: true; path: string }
  | { ok: false; aborted: true }
  | { ok: false; aborted: false; message: string; detail: string };

async function readGateProjects(): Promise<GateProjectsRead> {
  try {
    const result = await commands.getProjects();
    if (result.status === "ok") return { projects: result.data, error: null };
    return { projects: [], error: `getProjects returned error: ${JSON.stringify(result.error)}` };
  } catch (error) {
    return { projects: [], error: `getProjects threw: ${String(error)}` };
  }
}

function findProjectPath(
  projects: { project_id: string | null; path: string }[],
  projectId: string
): string | null {
  return normalizeProjectPath(projects.find((p) => p.project_id === projectId)?.path);
}

function findConflictingProject(
  projects: { project_id: string | null; path: string }[],
  projectId: string,
  path: string
) {
  return projects.find((p) => p.project_id !== projectId && normalizeProjectPath(p.path) === path);
}

async function readCurrentProjectPath(): Promise<{ path: string | null; error: string | null }> {
  try {
    const current = await commands.getCurrentProjectPath();
    if (current.status === "ok") return { path: normalizeProjectPath(current.data), error: null };
    return { path: null, error: `getCurrentProjectPath returned error: ${JSON.stringify(current.error)}` };
  } catch (error) {
    return { path: null, error: `getCurrentProjectPath threw: ${String(error)}` };
  }
}

function missingProjectPathFailure(
  projectId: string,
  selectedProjectId: string | null | undefined,
  read: GateProjectsRead,
  fallbackError: string | null
): ProjectPathLookup {
  const detail = [
    `projectId=${projectId}`,
    `selected=${selectedProjectId ?? "none"}`,
    `projects=${String(read.projects.length)}`,
    read.error,
    fallbackError,
  ].filter(Boolean).join("; ");
  const message = read.error
    ? "Could not load saved projects for this run."
    : selectedProjectId !== projectId
      ? "The run's project is missing from saved projects and does not match the active project."
      : "No saved project path was found for this run.";
  return { ok: false, aborted: false, message, detail };
}

async function readProjectsWithRetry(
  projectId: string,
  generation: number
): Promise<{ read: GateProjectsRead; path: string | null }> {
  // ProjectConfig also returns an empty list on a failed config read.
  // Retry only discovery, before any chat or provider side effects.
  let read = await readGateProjects();
  let path = findProjectPath(read.projects, projectId);
  if (!path && generation === getConnectionGeneration()) {
    const retried = await readGateProjects();
    // Preserve a non-empty list when the retry transiently fails or returns empty.
    if (retried.projects.length > 0 || read.projects.length === 0) read = retried;
    path = findProjectPath(read.projects, projectId);
  }
  return { read, path };
}

async function resolveKnownProjectPath(
  projectId: string,
  generation: number
): Promise<ProjectPathLookup> {
  const { read, path: listedPath } = await readProjectsWithRetry(projectId, generation);
  if (generation !== getConnectionGeneration()) return { ok: false, aborted: true };
  const selectedProjectId = getSelectedProjectScope()?.project_id;
  const fallback = !listedPath && projectId === selectedProjectId
    ? await readCurrentProjectPath()
    : { path: null, error: null };
  const path = listedPath ?? fallback.path;
  if (!path) return missingProjectPathFailure(projectId, selectedProjectId, read, fallback.error);
  const conflict = findConflictingProject(read.projects, projectId, path);
  if (!conflict) return { ok: true, path };
  return {
    ok: false,
    aborted: false,
    message: "Multiple saved projects share this run's project path.",
    detail: `projectId=${projectId} conflicts with ${conflict.project_id ?? "unknown"} at ${path}`,
  };
}

export async function gateProjectPath(projectId: string | null, generation: number): Promise<ProjectPathLookup> {
  try {
    if (projectId) return await resolveKnownProjectPath(projectId, generation);
    const current = await readCurrentProjectPath();
    if (current.path) return { ok: true, path: current.path };
    return {
      ok: false,
      aborted: false,
      message: "No active project path is configured for this run.",
      detail: current.error ?? "getCurrentProjectPath returned null",
    };
  } catch (error) {
    return {
      ok: false,
      aborted: false,
      message: "Unexpected error while resolving the saved project path.",
      detail: String(error),
    };
  }
}
