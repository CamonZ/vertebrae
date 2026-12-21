import { useUIStore } from "../stores/uiStore";
import { useEffect, useRef } from "react";
import { useLocation } from "react-router-dom";
import { usePanelExitTransition } from "../hooks/usePanelExitTransition";
import { projectTargetKey, type ProjectTarget } from "../query/projectTarget";
import { GLOBAL_ENTITY_PANEL_ID, TASK_DETAIL_PANEL_ID, type EntityPanelSelection } from "../stores/panels";
import { ArtifactPanelHost } from "./Artifacts/ArtifactPanelHost";
import {
  AtlasEntityPanel,
  StatusEntityPanel,
  UNAVAILABLE_PROJECT_MESSAGE,
} from "./AtlasEntityPanel";
import { useResolvedProjectTarget } from "./shared/vtbEntityScope";
import { TaskDetailPanel } from "./TaskDetail";
import { TaskDraftPanel } from "./TaskDetail/TaskDraftPanel";
import { AddProjectPanel } from "./AddProject/AddProjectPanel";
import { ProjectPanel } from "./ProjectPanel/ProjectPanel";
import { StepDraftPanel } from "./StepPanel/StepDraftPanel";
import { WorkflowDraftPanel } from "./WorkflowPanel/WorkflowDraftPanel";
import "./WorkflowAtlas/WorkflowAtlas.css";

function panelIdForSelection(
  selection: EntityPanelSelection,
  target: ProjectTarget
): string {
  if (
    (selection.type === "task" || selection.type === "draft") &&
    target.kind !== "unavailable" &&
    target.kind !== "loading"
  ) {
    return TASK_DETAIL_PANEL_ID;
  }
  return GLOBAL_ENTITY_PANEL_ID;
}

type TaskSlotSelection = Extract<EntityPanelSelection, { type: "task" } | { type: "draft" }>;

function TaskSlotPanel({
  selection,
  selectionRevision,
  target,
  closing,
  onExitAnimationEnd,
  onClose,
  onTaskSelect,
}: {
  selection: TaskSlotSelection;
  selectionRevision: number;
  target: ProjectTarget;
  closing: boolean;
  onExitAnimationEnd: (event: { target: EventTarget; currentTarget: EventTarget }) => void;
  onClose: () => void;
  onTaskSelect: (taskId: string) => void;
}) {
  const exit = { closing, onExitAnimationEnd, onClose };

  if (target.kind === "loading") {
    return <StatusEntityPanel title="Loading" message="Resolving conversation project..." {...exit} />;
  }

  if (target.kind === "unavailable") {
    return <StatusEntityPanel title="Project unavailable" message={UNAVAILABLE_PROJECT_MESSAGE} {...exit} />;
  }

  if (selection.type === "draft") {
    return (
      <TaskDraftPanel
        key={`draft:${projectTargetKey(target)}:${String(selectionRevision)}`}
        parentId={selection.parentId}
        target={target}
        {...exit}
      />
    );
  }

  return (
    <TaskDetailPanel
      key={`task:${projectTargetKey(target)}:${selection.taskId}`}
      taskId={selection.taskId}
      target={target}
      onTaskSelect={onTaskSelect}
      {...exit}
    />
  );
}

interface PanelExit {
  closing: boolean;
  onExitAnimationEnd: (event: { target: EventTarget; currentTarget: EventTarget }) => void;
  onClose: () => void;
}

function SelectedEntityPanel({
  selection,
  selectionRevision,
  target,
  exit,
  onTaskSelect,
  onHoverEdge,
}: {
  selection: EntityPanelSelection;
  selectionRevision: number;
  target: ProjectTarget;
  exit: PanelExit;
  onTaskSelect: (taskId: string) => void;
  onHoverEdge: (edgeId: string | null) => void;
}) {
  if (selection.type === "project_draft") {
    return <AddProjectPanel key={`project-draft:${String(selectionRevision)}`} {...exit} />;
  }

  if (selection.type === "project") {
    return <ProjectPanel key={`project:${selection.project.project_id}`} project={selection.project} {...exit} />;
  }

  const draftKey = `${projectTargetKey(target)}:${String(selectionRevision)}`;

  if (selection.type === "workflow_draft") {
    return <WorkflowDraftPanel key={`workflow-draft:${draftKey}`} factoryName={selection.factoryName} target={target} {...exit} />;
  }

  if (selection.type === "step_draft") {
    return <StepDraftPanel key={`step-draft:${draftKey}`} workflowId={selection.workflowId} target={target} {...exit} />;
  }

  if (selection.type === "task" || selection.type === "draft") {
    return <TaskSlotPanel selection={selection} selectionRevision={selectionRevision} target={target} onTaskSelect={onTaskSelect} {...exit} />;
  }

  return (
    <AtlasEntityPanel
      selection={selection}
      target={target}
      close={exit.onClose}
      onHoverEdge={onHoverEdge}
      closing={exit.closing}
      onExitAnimationEnd={exit.onExitAnimationEnd}
    />
  );
}

function PrimaryEntityPanel() {
  const selection = useUIStore((state) => state.project.selection);
  const selectionRevision = useUIStore(
    (state) => state.project.selectionRevision
  );
  const close = useUIStore((state) => state.close);
  const openTask = useUIStore((state) => state.openTask);
  const setHoveredEdge = useUIStore((state) => state.setHoveredEdge);
  const lastSelection = useRef<EntityPanelSelection | null>(null);
  if (selection) lastSelection.current = selection;

  const { pathname } = useLocation();
  const previousPathname = useRef(pathname);
  useEffect(() => {
    if (previousPathname.current === pathname) return;
    previousPathname.current = pathname;
    if (useUIStore.getState().project.selection) close();
  }, [pathname, close]);

  const {
    mounted: panelMounted,
    closing: panelClosing,
    onAnimationEnd: panelOnAnimationEnd,
  } = usePanelExitTransition(selection != null, 180);
  const activeSelection = selection ?? lastSelection.current;
  const resolvedTarget = useResolvedProjectTarget(
    activeSelection?.target ?? { kind: "selected" }
  );

  useEffect(() => {
    if (!selection) return;
    const panelId = panelIdForSelection(selection, resolvedTarget);
    const panels = useUIStore.getState();
    if (panels.chrome.stack.includes(panelId)) {
      panels.focus(panelId);
    }
  }, [resolvedTarget, selection, selectionRevision]);

  if (!panelMounted || !activeSelection) return null;

  return (
    <SelectedEntityPanel
      selection={activeSelection}
      selectionRevision={selectionRevision}
      target={resolvedTarget}
      exit={{ closing: panelClosing, onExitAnimationEnd: panelOnAnimationEnd, onClose: close }}
      onTaskSelect={(nextTaskId) => { openTask(nextTaskId, resolvedTarget); }}
      onHoverEdge={setHoveredEdge}
    />
  );
}

export function GlobalEntityPanelHost() {
  return (
    <>
      <PrimaryEntityPanel />
      <ArtifactPanelHost />
    </>
  );
}
