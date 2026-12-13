import { useEffect, useMemo, useRef } from "react";
import { useLocation } from "react-router-dom";
import type { ProjectScope } from "../bindings";
import { usePanelExitTransition } from "../hooks/usePanelExitTransition";
import { usePipelineSummary } from "../hooks/usePipelineSummary";
import {
  entityPanelScopeKey,
  GLOBAL_ENTITY_PANEL_ID,
  selectionEntityScope,
  useEntityPanelStore,
  type EntityPanelScope,
  type EntityPanelSelection,
} from "../stores/entityPanelStore";
import { ArtifactPanelHost } from "./Artifacts/ArtifactPanelHost";
import { TaskDetailPanel } from "./TaskDetail";
import {
  buildAtlasModel,
  StepInspector,
  WorkflowInspector,
  type AtlasModel,
  type AtlasSelection,
} from "./WorkflowAtlas";
import { selectionFromWorkflowTarget } from "./WorkflowAtlas/inspector/selection";
import { CloseIcon, FloatingDetailPanel, IconButton } from "./panels";
import "./WorkflowAtlas/WorkflowAtlas.css";

function selectionFromPanelTarget(
  model: AtlasModel,
  target: Exclude<EntityPanelSelection, { type: "task" }>
): AtlasSelection | null {
  return selectionFromWorkflowTarget(model, target);
}

function setAtlasSelection(
  selection: AtlasSelection,
  scope: EntityPanelScope
) {
  const store = useEntityPanelStore.getState();
  if (selection.type === "workflow") {
    store.openWorkflow(selection.workflowId, scope);
  } else {
    store.openStep(selection.stepId, selection.workflowId, scope);
  }
}

function EmptyAtlasPanel({
  title,
  message,
  onClose,
}: {
  title: string;
  message: string;
  onClose: () => void;
}) {
  return (
    <div className="wfd kindspine" data-no-pan>
      <div className="wfd-hd">
        <div className="wfd-hd-top">
          <span className="wfd-eyebrow">Entity Link</span>
          <span className="wfd-close">
            <IconButton onClick={onClose} ariaLabel="Close panel">
              <CloseIcon />
            </IconButton>
          </span>
        </div>
        <div className="wfd-title">{title}</div>
      </div>
      <div className="wfd-body">
        <section className="wfd-sec">
          <div
            className="wfd-placeholder"
            data-testid="global-entity-panel-status"
          >
            {message}
          </div>
        </section>
      </div>
    </div>
  );
}

const UNAVAILABLE_PROJECT_MESSAGE =
  "This conversation is not associated with an available project.";

function renderAtlasPanelContent(input: {
  panelScope: EntityPanelScope;
  explicitScope: ProjectScope | null | undefined;
  isLoading: boolean;
  error: string | null;
  model: AtlasModel | null;
  atlasSelection: AtlasSelection | null;
  close: () => void;
  onHoverEdge: (edgeId: string | null) => void;
}) {
  const empty = (title: string, message: string) => (
    <EmptyAtlasPanel title={title} message={message} onClose={input.close} />
  );

  if (input.panelScope.kind === "unavailable") {
    return empty("Project unavailable", UNAVAILABLE_PROJECT_MESSAGE);
  }
  if (input.isLoading) return empty("Loading", "Loading workflow topology...");
  if (input.error) return empty("Could not load entity", input.error);
  if (!input.model || !input.atlasSelection) {
    return empty(
      "Entity not found",
      "The linked workflow or step is not available in this project."
    );
  }

  const onSelect = (next: AtlasSelection) => {
    setAtlasSelection(next, input.panelScope);
  };

  if (input.atlasSelection.type === "workflow") {
    return (
      <WorkflowInspector
        model={input.model}
        workflowId={input.atlasSelection.workflowId}
        scope={input.explicitScope}
        onSelect={onSelect}
        onClose={input.close}
        onHoverEdge={input.onHoverEdge}
      />
    );
  }

  return (
    <StepInspector
      model={input.model}
      workflowId={input.atlasSelection.workflowId}
      stepId={input.atlasSelection.stepId}
      scope={input.explicitScope}
      onSelect={onSelect}
      onClose={input.close}
      onDeleted={input.close}
    />
  );
}

function AtlasEntityPanel({
  selection,
  close,
  onHoverEdge,
  closing,
  onExitAnimationEnd,
}: {
  selection: Exclude<EntityPanelSelection, { type: "task" }>;
  close: () => void;
  onHoverEdge: (edgeId: string | null) => void;
  closing: boolean;
  onExitAnimationEnd: (event: {
    target: EventTarget;
    currentTarget: EventTarget;
  }) => void;
}) {
  const panelScope = selectionEntityScope(selection);
  const explicitScope =
    panelScope.kind === "project"
      ? panelScope.scope
      : panelScope.kind === "unavailable"
        ? null
        : undefined;
  const { summary, isLoading, error } = usePipelineSummary(explicitScope);
  const model = useMemo(
    () => (summary ? buildAtlasModel(summary) : null),
    [summary]
  );
  const atlasSelection = useMemo(
    () => (model ? selectionFromPanelTarget(model, selection) : null),
    [model, selection]
  );
  const selectionKey = `${entityPanelScopeKey(panelScope)}:${selection.type}:${
    selection.type === "workflow"
      ? selection.workflowId
      : `${selection.workflowId ?? ""}:${selection.stepId}`
  }`;
  const resolvedSelectionKey = useRef<string | null>(null);

  useEffect(() => {
    if (panelScope.kind === "unavailable") return;

    if (atlasSelection) {
      resolvedSelectionKey.current = selectionKey;
    } else if (
      model &&
      !isLoading &&
      !error &&
      resolvedSelectionKey.current === selectionKey
    ) {
      close();
    }
  }, [
    atlasSelection,
    close,
    error,
    isLoading,
    model,
    panelScope.kind,
    selectionKey,
  ]);

  const content = renderAtlasPanelContent({
    panelScope,
    explicitScope,
    isLoading,
    error,
    model,
    atlasSelection,
    close,
    onHoverEdge,
  });

  return (
    <FloatingDetailPanel
      panelId={GLOBAL_ENTITY_PANEL_ID}
      widthStorageKey="global-entity-panel-width"
      className="workflow-atlas detail-opaque"
      closing={closing}
      onExitAnimationEnd={onExitAnimationEnd}
      onClose={close}
      testId="global-entity-panel"
    >
      {content}
    </FloatingDetailPanel>
  );
}

function PrimaryEntityPanel() {
  const selection = useEntityPanelStore((state) => state.selection);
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

  if (!panelMounted || !activeSelection) return null;

  if (activeSelection.type === "task") {
    const taskScope = selectionEntityScope(activeSelection);

    if (taskScope.kind === "unavailable") {
      return (
        <FloatingDetailPanel
          panelId="global-entity-panel"
          widthStorageKey="global-entity-panel-width"
          className="workflow-atlas detail-opaque"
          closing={panelClosing}
          onExitAnimationEnd={panelOnAnimationEnd}
          onClose={close}
          testId="global-entity-panel"
        >
          <EmptyAtlasPanel
            title="Project unavailable"
            message="This conversation is not associated with an available project."
            onClose={close}
          />
        </FloatingDetailPanel>
      );
    }

    return (
      <TaskDetailPanel
        key={`task:${entityPanelScopeKey(taskScope)}:${activeSelection.taskId}`}
        taskId={activeSelection.taskId}
        scope={taskScope.kind === "project" ? taskScope.scope : undefined}
        closing={panelClosing}
        onExitAnimationEnd={panelOnAnimationEnd}
        onClose={close}
        onTaskSelect={(nextTaskId) => {
          openTask(nextTaskId, taskScope);
        }}
      />
    );
  }

  return (
    <AtlasEntityPanel
      selection={activeSelection}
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
