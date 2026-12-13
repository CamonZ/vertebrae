import { create } from "zustand";
import {
  sameProjectTarget,
  SELECTED_PROJECT_TARGET,
  targetsSelectedProject,
  type ProjectTarget,
} from "../query/projectTarget";
import { useSelectedProjectScope } from "./projectSelection";

export const TASK_DETAIL_PANEL_ID = "task-detail";
export const GLOBAL_ENTITY_PANEL_ID = "global-entity-panel";
export const ARTIFACT_INSPECTOR_PANEL_ID = "artifact-inspector";

export type EntityPanelSelection =
  | { type: "task"; taskId: string; target: ProjectTarget }
  | { type: "workflow"; workflowId: string; target: ProjectTarget }
  | {
      type: "step";
      stepId: string;
      workflowId?: string | null;
      target: ProjectTarget;
    };

export interface EntityArtifactSelection {
  id: string;
  target: ProjectTarget;
}

interface EntityPanelState {
  selection: EntityPanelSelection | null;
  selectionRevision: number;
  artifact: EntityArtifactSelection | null;
  artifactRevision: number;
  hoveredEdgeId: string | null;
  openArtifact: (artifactId: string, target?: ProjectTarget) => void;
  closeArtifact: () => void;
  openTask: (taskId: string, target?: ProjectTarget) => void;
  openWorkflow: (workflowId: string, target?: ProjectTarget) => void;
  openStep: (
    stepId: string,
    workflowId?: string | null,
    target?: ProjectTarget
  ) => void;
  setHoveredEdge: (edgeId: string | null) => void;
  close: () => void;
  reset: () => void;
}

function keepsTaskArtifact(
  state: Pick<EntityPanelState, "selection" | "artifact">,
  taskId: string,
  target: ProjectTarget
): boolean {
  return (
    state.selection?.type === "task" &&
    state.selection.taskId === taskId &&
    sameProjectTarget(state.selection.target, target) &&
    state.artifact !== null &&
    sameProjectTarget(state.artifact.target, target)
  );
}

export const useEntityPanelStore = create<EntityPanelState>((set) => ({
  selection: null,
  selectionRevision: 0,
  artifact: null,
  artifactRevision: 0,
  hoveredEdgeId: null,
  openArtifact: (artifactId, target = SELECTED_PROJECT_TARGET) => {
    set((state) => ({
      artifact: { id: artifactId, target },
      artifactRevision: state.artifactRevision + 1,
      selection:
        state.selection?.type === "task" &&
        sameProjectTarget(state.selection.target, target)
          ? state.selection
          : null,
      hoveredEdgeId: null,
    }));
  },
  closeArtifact: () => set({ artifact: null }),
  openTask: (taskId, target = SELECTED_PROJECT_TARGET) => {
    set((state) => ({
      selection: { type: "task", taskId, target },
      selectionRevision: state.selectionRevision + 1,
      artifact: keepsTaskArtifact(state, taskId, target)
        ? state.artifact
        : null,
      hoveredEdgeId: null,
    }));
  },
  openWorkflow: (workflowId, target = SELECTED_PROJECT_TARGET) => {
    set((state) => ({
      selection: { type: "workflow", workflowId, target },
      selectionRevision: state.selectionRevision + 1,
      artifact: null,
      hoveredEdgeId: null,
    }));
  },
  openStep: (stepId, workflowId = null, target = SELECTED_PROJECT_TARGET) => {
    set((state) => ({
      selection: { type: "step", stepId, workflowId, target },
      selectionRevision: state.selectionRevision + 1,
      artifact: null,
      hoveredEdgeId: null,
    }));
  },
  setHoveredEdge: (hoveredEdgeId) => set({ hoveredEdgeId }),
  close: () => set({ selection: null, hoveredEdgeId: null }),
  reset: () => set({ selection: null, artifact: null, hoveredEdgeId: null }),
}));

export function useSelectedProjectEntitySelection(): EntityPanelSelection | null {
  const selection = useEntityPanelStore((state) => state.selection);
  const selectedScope = useSelectedProjectScope();

  return selection && targetsSelectedProject(selection.target, selectedScope)
    ? selection
    : null;
}

export function useSelectedProjectTaskId(): string | null {
  const selection = useSelectedProjectEntitySelection();
  return selection?.type === "task" ? selection.taskId : null;
}

export function useSelectedProjectArtifactId(): string | null {
  const artifact = useEntityPanelStore((state) => state.artifact);
  const selectedScope = useSelectedProjectScope();

  return artifact && targetsSelectedProject(artifact.target, selectedScope)
    ? artifact.id
    : null;
}
