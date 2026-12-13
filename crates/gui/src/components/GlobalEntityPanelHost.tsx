import { useEffect, useRef } from "react";
import { useLocation } from "react-router-dom";
import { usePanelExitTransition } from "../hooks/usePanelExitTransition";
import { projectTargetKey, type ProjectTarget } from "../query/projectTarget";
import {
  GLOBAL_ENTITY_PANEL_ID,
  TASK_DETAIL_PANEL_ID,
  useEntityPanelStore,
  type EntityPanelSelection,
} from "../stores/entityPanelStore";
import { usePanelFocusStore } from "../stores/panelFocusStore";
import { ArtifactPanelHost } from "./Artifacts/ArtifactPanelHost";
import {
  AtlasEntityPanel,
  StatusEntityPanel,
  UNAVAILABLE_PROJECT_MESSAGE,
} from "./AtlasEntityPanel";
import { useResolvedProjectTarget } from "./shared/vtbEntityScope";
import { TaskDetailPanel } from "./TaskDetail";
import "./WorkflowAtlas/WorkflowAtlas.css";

function panelIdForSelection(
  selection: EntityPanelSelection,
  target: ProjectTarget
): string {
  if (
    selection.type === "task" &&
    target.kind !== "unavailable" &&
    target.kind !== "loading"
  ) {
    return TASK_DETAIL_PANEL_ID;
  }
  return GLOBAL_ENTITY_PANEL_ID;
}

function PrimaryEntityPanel() {
  const selection = useEntityPanelStore((state) => state.selection);
  const selectionRevision = useEntityPanelStore(
    (state) => state.selectionRevision
  );
  const close = useEntityPanelStore((state) => state.close);
  const openTask = useEntityPanelStore((state) => state.openTask);
  const setHoveredEdge = useEntityPanelStore((state) => state.setHoveredEdge);
  const lastSelection = useRef<EntityPanelSelection | null>(null);
  if (selection) lastSelection.current = selection;

  const { pathname } = useLocation();
  const previousPathname = useRef(pathname);
  useEffect(() => {
    if (previousPathname.current === pathname) return;
    previousPathname.current = pathname;
    if (useEntityPanelStore.getState().selection) close();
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
    const panels = usePanelFocusStore.getState();
    if (panels.stack.includes(panelId)) {
      panels.focus(panelId);
    }
  }, [resolvedTarget, selection, selectionRevision]);

  if (!panelMounted || !activeSelection) return null;

  if (activeSelection.type === "task") {
    if (resolvedTarget.kind === "loading") {
      return (
        <StatusEntityPanel
          title="Loading"
          message="Resolving conversation project..."
          closing={panelClosing}
          onExitAnimationEnd={panelOnAnimationEnd}
          onClose={close}
        />
      );
    }
    if (resolvedTarget.kind === "unavailable") {
      return (
        <StatusEntityPanel
          title="Project unavailable"
          message={UNAVAILABLE_PROJECT_MESSAGE}
          closing={panelClosing}
          onExitAnimationEnd={panelOnAnimationEnd}
          onClose={close}
        />
      );
    }

    return (
      <TaskDetailPanel
        key={`task:${projectTargetKey(resolvedTarget)}:${activeSelection.taskId}`}
        taskId={activeSelection.taskId}
        target={resolvedTarget}
        closing={panelClosing}
        onExitAnimationEnd={panelOnAnimationEnd}
        onClose={close}
        onTaskSelect={(nextTaskId) => {
          openTask(nextTaskId, resolvedTarget);
        }}
      />
    );
  }

  return (
    <AtlasEntityPanel
      selection={activeSelection}
      target={resolvedTarget}
      close={close}
      onHoverEdge={setHoveredEdge}
      closing={panelClosing}
      onExitAnimationEnd={panelOnAnimationEnd}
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
