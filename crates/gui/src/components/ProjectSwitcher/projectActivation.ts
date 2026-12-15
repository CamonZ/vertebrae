import { commands } from "../../bindings";
import { cacheCurrentProject } from "../../hooks/useCurrentProject";
import { errorMessage } from "../../query/commandResult";
import { selectProjectScope } from "../../stores";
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

function recordProjectUse(slug: string) {
  const uses = loadProjectUses().set(slug, Date.now());

  try {
    window.localStorage.setItem(PROJECT_USES_KEY, serializeProjectUses(uses));
  } catch {
    return;
  }
}

export async function activateProject(
  project: SwitcherProject
): Promise<ActivationResult> {
  try {
    const result = await commands.setCurrentProject(project.slug);
    if (result.status === "error") {
      return { status: "error", message: result.error.message };
    }

    selectProjectScope(result.data);
    if (result.data.scope) cacheCurrentProject(result.data.scope, project);
    recordProjectUse(project.slug);

    return { status: "ok" };
  } catch (error) {
    return { status: "error", message: errorMessage(error) };
  }
}
