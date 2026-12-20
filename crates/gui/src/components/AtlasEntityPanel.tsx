import { useEffect, useMemo, useRef } from "react";
import type { PipelineWorkflow } from "../bindings";
import { usePipelineSummary } from "../hooks/usePipelineSummary";
import { projectTargetKey, type ProjectTarget } from "../query/projectTarget";
import { GLOBAL_ENTITY_PANEL_ID, type WorkflowEntitySelection } from "../stores/panels";
import { useCrossProjectLabel } from "./shared/vtbEntityScope";
import { StepInspector } from "./WorkflowAtlas";
import { resolveWorkflowSelection, type WorkflowPanelSelection } from "./WorkflowAtlas/inspector/selection";
import { WorkflowPanel } from "./WorkflowPanel/WorkflowPanel";
import { CloseIcon, FloatingDetailPanel, IconButton } from "./panels";

export const UNAVAILABLE_PROJECT_MESSAGE =
  "This conversation is not associated with an available project.";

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
  workflows: readonly PipelineWorkflow[] | null;
  resolved: WorkflowPanelSelection | null;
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
  if (!input.workflows || !input.resolved) {
    return empty(
      "Entity not found",
      "The linked workflow or step is not available in this project."
    );
  }

  if (input.resolved.type === "workflow") {
    return (
      <WorkflowPanel
        key={input.resolved.workflow.id}
        workflow={input.resolved.workflow}
        workflows={input.workflows}
        target={input.target}
        onClose={input.close}
        onHoverEdge={input.onHoverEdge}
      />
    );
  }

  return (
    <StepInspector
      workflows={input.workflows}
      workflow={input.resolved.workflow}
      stepId={input.resolved.stepId}
      target={input.target}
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
  selection: WorkflowEntitySelection;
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
  const workflows = summary?.workflows ?? null;
  const resolved = useMemo(
    () => (workflows ? resolveWorkflowSelection(workflows, selection) : null),
    [workflows, selection]
  );
  const selectionKey = `${projectTargetKey(target)}:${selection.type}:${
    selection.type === "workflow"
      ? selection.workflowId
      : `${selection.workflowId ?? ""}:${selection.stepId}`
  }`;
  const resolvedSelectionKey = useRef<string | null>(null);

  useEffect(() => {
    if (target.kind === "unavailable" || target.kind === "loading") return;

    if (resolved) {
      resolvedSelectionKey.current = selectionKey;
    } else if (
      workflows &&
      !isLoading &&
      !error &&
      resolvedSelectionKey.current === selectionKey
    ) {
      close();
    }
  }, [resolved, close, error, isLoading, workflows, target.kind, selectionKey]);

  const content = renderAtlasPanelContent({
    target,
    isLoading,
    error,
    workflows,
    resolved,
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
