import { create } from "zustand";
import type { ProjectScope } from "../bindings";
import { usePanelFocusStore } from "./panelFocusStore";
import { projectScopeKey, sameProjectScope } from "./projectSelection";

export const TASK_DETAIL_PANEL_ID = "task-detail";
export const GLOBAL_ENTITY_PANEL_ID = "global-entity-panel";
export const ARTIFACT_INSPECTOR_PANEL_ID = "artifact-inspector";

export type EntityPanelScope =
  | { kind: "selected" }
  | { kind: "project"; scope: ProjectScope }
  | { kind: "unavailable" };

export const SELECTED_ENTITY_SCOPE: EntityPanelScope = { kind: "selected" };

export const UNAVAILABLE_ENTITY_SCOPE: EntityPanelScope = {
  kind: "unavailable",
};

export function sameEntityPanelScope(
  left: EntityPanelScope,
  right: EntityPanelScope
): boolean {
  if (left.kind !== right.kind) return false;
  if (left.kind === "project" && right.kind === "project") {
    return sameProjectScope(left.scope, right.scope);
  }
  return true;
}

export function entityPanelScopeKey(scope: EntityPanelScope): string {
  if (scope.kind === "project") {
    return `project:${projectScopeKey(scope.scope)}`;
  }
  return scope.kind;
}

export function selectionEntityScope(
  selection: { scope?: EntityPanelScope } | null | undefined
): EntityPanelScope {
  return selection?.scope ?? SELECTED_ENTITY_SCOPE;
}

export type EntityPanelSelection =
  | { type: "task"; taskId: string; scope?: EntityPanelScope }
  | { type: "workflow"; workflowId: string; scope?: EntityPanelScope }
  | {
      type: "step";
      stepId: string;
      workflowId?: string | null;
      scope?: EntityPanelScope;
    };

function withOptionalScope<T extends object>(
  selection: T,
  scope: EntityPanelScope
): T & { scope?: EntityPanelScope } {
  return scope.kind === "selected" ? selection : { ...selection, scope };
}

interface EntityPanelState {
  selection: EntityPanelSelection | null;
  artifactId: string | null;
  artifactScope: EntityPanelScope;
  openArtifact: (artifactId: string, scope?: EntityPanelScope) => void;
  closeArtifact: () => void;
  hoveredEdgeId: string | null;
  openTask: (taskId: string, scope?: EntityPanelScope) => void;
  openWorkflow: (workflowId: string, scope?: EntityPanelScope) => void;
  openStep: (
    stepId: string,
    workflowId?: string | null,
    scope?: EntityPanelScope
  ) => void;
  setHoveredEdge: (edgeId: string | null) => void;
  close: () => void;
  reset: () => void;
}

function keepsTaskArtifact(
  state: Pick<EntityPanelState, "selection" | "artifactScope">,
  taskId: string,
  scope: EntityPanelScope
): boolean {
  return (
    state.selection?.type === "task" &&
    state.selection.taskId === taskId &&
    sameEntityPanelScope(selectionEntityScope(state.selection), scope) &&
    sameEntityPanelScope(state.artifactScope, scope)
  );
}

function focusOpenPanel(panelId: string) {
  const panels = usePanelFocusStore.getState();
  if (panels.stack.includes(panelId)) {
    panels.focus(panelId);
  }
}

export const useEntityPanelStore = create<EntityPanelState>((set) => ({
  selection: null,
  artifactId: null,
  artifactScope: SELECTED_ENTITY_SCOPE,
  openArtifact: (artifactId, scope = SELECTED_ENTITY_SCOPE) => {
    set((state) => ({
      artifactId,
      artifactScope: scope,
      selection:
        state.selection?.type === "task" &&
        sameEntityPanelScope(selectionEntityScope(state.selection), scope)
          ? state.selection
          : null,
      hoveredEdgeId: null,
    }));
    focusOpenPanel(ARTIFACT_INSPECTOR_PANEL_ID);
  },
  closeArtifact: () =>
    set({ artifactId: null, artifactScope: SELECTED_ENTITY_SCOPE }),
  hoveredEdgeId: null,
  openTask: (taskId, scope = SELECTED_ENTITY_SCOPE) => {
    set((state) => {
      const keepArtifact = keepsTaskArtifact(state, taskId, scope);
      return {
        selection: withOptionalScope({ type: "task" as const, taskId }, scope),
        artifactId: keepArtifact ? state.artifactId : null,
        artifactScope: keepArtifact
          ? state.artifactScope
          : SELECTED_ENTITY_SCOPE,
        hoveredEdgeId: null,
      };
    });
    focusOpenPanel(
      scope.kind === "unavailable"
        ? GLOBAL_ENTITY_PANEL_ID
        : TASK_DETAIL_PANEL_ID
    );
  },
  openWorkflow: (workflowId, scope = SELECTED_ENTITY_SCOPE) => {
    set({
      selection: withOptionalScope(
        { type: "workflow" as const, workflowId },
        scope
      ),
      artifactId: null,
      artifactScope: SELECTED_ENTITY_SCOPE,
      hoveredEdgeId: null,
    });
    focusOpenPanel(GLOBAL_ENTITY_PANEL_ID);
  },
  openStep: (stepId, workflowId = null, scope = SELECTED_ENTITY_SCOPE) => {
    set({
      selection: withOptionalScope(
        { type: "step" as const, stepId, workflowId },
        scope
      ),
      artifactId: null,
      artifactScope: SELECTED_ENTITY_SCOPE,
      hoveredEdgeId: null,
    });
    focusOpenPanel(GLOBAL_ENTITY_PANEL_ID);
  },
  setHoveredEdge: (hoveredEdgeId) => set({ hoveredEdgeId }),
  close: () => set({ selection: null, hoveredEdgeId: null }),
  reset: () =>
    set({
      selection: null,
      artifactId: null,
      artifactScope: SELECTED_ENTITY_SCOPE,
      hoveredEdgeId: null,
    }),
}));
