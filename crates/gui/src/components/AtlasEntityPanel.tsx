import { useUIStore } from "../stores/uiStore";
import { useEffect, useMemo, useRef } from "react";
import { usePipelineSummary } from "../hooks/usePipelineSummary";
import { projectTargetKey, type ProjectTarget } from "../query/projectTarget";
import { GLOBAL_ENTITY_PANEL_ID, type EntityPanelSelection } from "../stores/panels";
import { useCrossProjectLabel } from "./shared/vtbEntityScope";
import {
  buildAtlasModel,
  StepInspector,
  WorkflowInspector,
  type AtlasModel,
  type AtlasSelection,
} from "./WorkflowAtlas";
import { selectionFromWorkflowTarget } from "./WorkflowAtlas/inspector/selection";
import { CloseIcon, FloatingDetailPanel, IconButton } from "./panels";

export const UNAVAILABLE_PROJECT_MESSAGE =
  "This conversation is not associated with an available project.";

function setAtlasSelection(selection: AtlasSelection, target: ProjectTarget) {
  const store = useUIStore.getState();
  if (selection.type === "workflow") {
    store.openWorkflow(selection.workflowId, target);
  } else {
    store.openStep(selection.stepId, selection.workflowId, target);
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
      <div className="wfd-hd pane-head">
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

export function StatusEntityPanel({
  title,
  message,
  closing,
  onExitAnimationEnd,
  onClose,
}: {
  title: string;
  message: string;
  closing: boolean;
  onExitAnimationEnd: (event: {
    target: EventTarget;
    currentTarget: EventTarget;
  }) => void;
  onClose: () => void;
}) {
  return (
    <FloatingDetailPanel
      panelId={GLOBAL_ENTITY_PANEL_ID}
      widthStorageKey="global-entity-panel-width"
      className="workflow-atlas"
      closing={closing}
      onExitAnimationEnd={onExitAnimationEnd}
      onClose={onClose}
      testId="global-entity-panel"
    >
      <EmptyAtlasPanel title={title} message={message} onClose={onClose} />
    </FloatingDetailPanel>
  );
}

function renderAtlasPanelContent(input: {
  target: ProjectTarget;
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

  if (input.target.kind === "unavailable") {
    return empty("Project unavailable", UNAVAILABLE_PROJECT_MESSAGE);
  }
  if (input.target.kind === "loading" || input.isLoading) {
    return empty("Loading", "Loading workflow topology...");
  }
  if (input.error) return empty("Could not load entity", input.error);
  if (!input.model || !input.atlasSelection) {
    return empty(
      "Entity not found",
      "The linked workflow or step is not available in this project."
    );
  }

  const onSelect = (next: AtlasSelection) => {
    setAtlasSelection(next, input.target);
  };

  if (input.atlasSelection.type === "workflow") {
    return (
      <WorkflowInspector
        model={input.model}
        workflowId={input.atlasSelection.workflowId}
        target={input.target}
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
      target={input.target}
      onSelect={onSelect}
      onClose={input.close}
      onDeleted={input.close}
    />
  );
}

export function AtlasEntityPanel({
  selection,
  target,
  close,
  onHoverEdge,
  closing,
  onExitAnimationEnd,
}: {
  selection: Exclude<EntityPanelSelection, { type: "task" } | { type: "draft" }>;
  target: ProjectTarget;
  close: () => void;
  onHoverEdge: (edgeId: string | null) => void;
  closing: boolean;
  onExitAnimationEnd: (event: {
    target: EventTarget;
    currentTarget: EventTarget;
  }) => void;
}) {
  const { summary, isLoading, error } = usePipelineSummary(target);
  const crossProjectLabel = useCrossProjectLabel(target);
  const model = useMemo(
    () => (summary ? buildAtlasModel(summary) : null),
    [summary]
  );
  const atlasSelection = useMemo(
    () => (model ? selectionFromWorkflowTarget(model, selection) : null),
    [model, selection]
  );
  const selectionKey = `${projectTargetKey(target)}:${selection.type}:${
    selection.type === "workflow"
      ? selection.workflowId
      : `${selection.workflowId ?? ""}:${selection.stepId}`
  }`;
  const resolvedSelectionKey = useRef<string | null>(null);

  useEffect(() => {
    if (target.kind === "unavailable" || target.kind === "loading") return;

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
  }, [atlasSelection, close, error, isLoading, model, target.kind, selectionKey]);

  const content = renderAtlasPanelContent({
    target,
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
      className="workflow-atlas"
      closing={closing}
      onExitAnimationEnd={onExitAnimationEnd}
      onClose={close}
      testId="global-entity-panel"
    >
      {crossProjectLabel && (
        <div
          data-testid="cross-project-indicator"
          className="border-b border-[var(--color-line)] px-4 py-1.5 font-mono text-meta text-[var(--color-accent)]"
        >
          {crossProjectLabel}
        </div>
      )}
      {content}
    </FloatingDetailPanel>
  );
}
