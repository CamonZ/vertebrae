import { commands, type SavedProject } from "../../bindings";
import { cacheCurrentProject } from "../../hooks/useCurrentProject";
import { errorMessage } from "../../query/commandResult";
import { queryClient } from "../../query/queryClient";
import { savedProjectsOptions } from "../../query/savedProjects";
import { selectProjectScope } from "../../stores";
import {
  getSelectedProjectScope,
  setConversationScope,
} from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { fillEmptyChatPanel } from "../../utils/chatVisibility";
import {
  parseProjectUses,
  serializeProjectUses,
  type SwitcherProject,
} from "./projectSwitcherModel";

const PROJECT_USES_KEY = "vertebrae.projectSwitcher.uses";

export type ActivationResult =
  | { status: "ok" }
  | { status: "error"; message: string };

export function loadProjectUses(): Map<string, number> {
  try {
    return parseProjectUses(window.localStorage.getItem(PROJECT_USES_KEY));
  } catch {
    return new Map();
  }
}

export function recordProjectUse(slug: string) {
  const uses = loadProjectUses().set(slug, Date.now());

  try {
    window.localStorage.setItem(PROJECT_USES_KEY, serializeProjectUses(uses));
  } catch {
    return;
  }
}

export function returnToProject(project: SwitcherProject) {
  setConversationScope("project");
  recordProjectUse(project.slug);
  fillEmptyChatPanel();
}

export async function activateProject(
  project: SavedProject
): Promise<ActivationResult> {
  try {
    const result = await commands.setCurrentProject(project.slug);
    if (result.status === "error") {
      return { status: "error", message: result.error.message };
    }

    selectProjectScope(result.data);
    const { scope } = result.data;
    // Overlapping switches can answer with the scope of a later selection.
    if (scope && scope.project_id === project.project_id)
      cacheCurrentProject(scope, project);
    recordProjectUse(project.slug);
    fillEmptyChatPanel();

    return { status: "ok" };
  } catch (error) {
    return { status: "error", message: errorMessage(error) };
  }
}

async function findSavedProject(projectId: string) {
  const selected = getSelectedProjectScope();
  const projects = await queryClient.fetchQuery({
    ...savedProjectsOptions(selected?.connection_id ?? null),
    staleTime: 0,
  });

  return projects.find((project) => project.project_id === projectId);
}

export async function openProjectById(projectId: string): Promise<boolean> {
  if (getSelectedProjectScope()?.project_id === projectId) return true;

  const project = await findSavedProject(projectId).catch(() => undefined);
  const result = project && (await activateProject(project));
  if (result?.status === "ok") return true;

  useUIStore.getState().openSwitcher();
  return false;
}
