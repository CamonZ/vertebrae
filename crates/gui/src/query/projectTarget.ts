import type { ProjectScope } from "../bindings";
import {
  getConnectionGeneration,
  isCurrentProjectScopeGeneration,
  projectScopeKey,
  sameProjectScope,
  useConnectionGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../stores/projectSelection";

export type ProjectTarget =
  | { kind: "selected" }
  | { kind: "project"; scope: ProjectScope }
  | { kind: "loading"; projectPath?: string | null }
  | { kind: "unavailable" };

export type KnownProjectTarget = Extract<ProjectTarget, { kind: "project" }>;

export const SELECTED_PROJECT_TARGET: ProjectTarget = { kind: "selected" };

export const UNAVAILABLE_PROJECT_TARGET: ProjectTarget = {
  kind: "unavailable",
};

export function loadingProjectTarget(
  projectPath?: string | null
): ProjectTarget {
  return projectPath ? { kind: "loading", projectPath } : { kind: "loading" };
}

export function projectTargetForScope(scope: ProjectScope): KnownProjectTarget {
  return { kind: "project", scope };
}

export function sameProjectTarget(
  left: ProjectTarget,
  right: ProjectTarget
): boolean {
  if (left.kind !== right.kind) return false;
  if (left.kind === "project" && right.kind === "project") {
    return sameProjectScope(left.scope, right.scope);
  }
  if (left.kind === "loading" && right.kind === "loading") {
    return (left.projectPath ?? null) === (right.projectPath ?? null);
  }
  return true;
}

export function projectTargetKey(target: ProjectTarget): string {
  if (target.kind === "project") {
    return `project:${projectScopeKey(target.scope)}`;
  }
  if (target.kind === "loading" && target.projectPath) {
    return `loading:${target.projectPath}`;
  }
  return target.kind;
}

export function targetsSelectedProject(
  target: ProjectTarget,
  selected: ProjectScope | null
): boolean {
  if (target.kind === "selected") return true;
  if (target.kind === "project") {
    return sameProjectScope(target.scope, selected);
  }
  return false;
}

export interface ResolvedProjectQueryTarget {
  target: ProjectTarget;
  scope: ProjectScope | null;
  canQuery: boolean;
  isLoadingTarget: boolean;
  isResultCurrent: () => boolean;
}

export function useProjectQueryTarget(
  target: ProjectTarget = SELECTED_PROJECT_TARGET
): ResolvedProjectQueryTarget {
  const selectedScope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const connectionGeneration = useConnectionGeneration();

  if (target.kind === "project") {
    return {
      target,
      scope: target.scope,
      canQuery: true,
      isLoadingTarget: false,
      isResultCurrent: () => connectionGeneration === getConnectionGeneration(),
    };
  }

  if (target.kind === "selected") {
    return {
      target,
      scope: selectedScope,
      canQuery: true,
      isLoadingTarget: false,
      isResultCurrent: () => isCurrentProjectScopeGeneration(viewGeneration),
    };
  }

  return {
    target,
    scope: null,
    canQuery: false,
    isLoadingTarget: target.kind === "loading",
    isResultCurrent: () => false,
  };
}
