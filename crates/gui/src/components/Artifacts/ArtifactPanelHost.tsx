import { useEffect, useRef } from "react";
import { useArtifactPresentation } from "../../hooks/useArtifactPresentation";
import { usePanelExitTransition } from "../../hooks/usePanelExitTransition";
import { useTaskArtifacts } from "../../hooks/useTaskArtifacts";
import {
  projectTargetKey,
  sameProjectTarget,
  SELECTED_PROJECT_TARGET,
  type ProjectTarget,
} from "../../query/projectTarget";
import {
  ARTIFACT_INSPECTOR_PANEL_ID,
  TASK_DETAIL_PANEL_ID,
  useEntityPanelStore,
  type EntityArtifactSelection,
} from "../../stores/entityPanelStore";
import { usePanelFocusStore } from "../../stores/panelFocusStore";
import { useProjectScopeGeneration } from "../../stores/projectSelection";
import {
  useCrossProjectLabel,
  useResolvedProjectTarget,
  VtbEntityScopeProvider,
} from "../shared/vtbEntityScope";
import { ArtifactInspectorPanel } from "./ArtifactInspectorPanel";

interface ResolvedArtifactPanelProps {
  artifactId: string;
  target: ProjectTarget;
  closing: boolean;
  onExitAnimationEnd: ReturnType<
    typeof usePanelExitTransition
  >["onAnimationEnd"];
}

function artifactPanelStatus(
  target: ProjectTarget,
  presentation: ReturnType<typeof useArtifactPresentation>,
  hasArtifact: boolean
) {
  if (target.kind === "unavailable") {
    return (
      <p role="alert">
        This conversation is not associated with an available project.
      </p>
    );
  }

  if (target.kind === "loading" || presentation.isLoading) {
    return <p role="status">Loading artifact…</p>;
  }

  if (presentation.isError) {
    return (
      <div role="alert">
        Could not load the artifact.{" "}
        <button
          type="button"
          className="link"
          onClick={() => void presentation.refetch()}
        >
          Retry artifact
        </button>
      </div>
    );
  }

  if (!hasArtifact) {
    return (
      <p role="alert">
        This artifact is missing or unavailable in this project.
      </p>
    );
  }

  return null;
}

function shouldCloseDetachedTask(
  artifactId: string,
  target: ProjectTarget,
  taskId: string | null
): boolean {
  const state = useEntityPanelStore.getState();

  return (
    state.artifact?.id === artifactId &&
    sameProjectTarget(state.artifact.target, target) &&
    state.selection?.type === "task" &&
    state.selection.taskId === taskId &&
    sameProjectTarget(state.selection.target, target)
  );
}

function ResolvedArtifactPanel({
  artifactId,
  target: rawTarget,
  closing,
  onExitAnimationEnd,
}: ResolvedArtifactPanelProps) {
  const target = useResolvedProjectTarget(rawTarget);
  const crossProjectLabel = useCrossProjectLabel(target);
  const taskSelection = useEntityPanelStore((state) =>
    state.selection?.type === "task" ? state.selection : null
  );
  const closeArtifact = useEntityPanelStore((state) => state.closeArtifact);

  const sameTaskTarget =
    taskSelection != null && sameProjectTarget(taskSelection.target, rawTarget);
  const taskId = sameTaskTarget ? taskSelection.taskId : null;

  const presentation = useArtifactPresentation(artifactId, target);
  const resolvedArtifact =
    target.kind !== "unavailable" &&
    target.kind !== "loading" &&
    presentation.isSuccess
      ? presentation.data
      : null;
  const taskArtifacts = useTaskArtifacts(
    taskId,
    sameTaskTarget ? target : SELECTED_PROJECT_TARGET
  );
  const relationshipKnown =
    taskId != null && !taskArtifacts.isLoading && !taskArtifacts.error;
  const attachment = relationshipKnown
    ? taskArtifacts.artifacts.find((artifact) => artifact.id === artifactId)
    : undefined;

  useEffect(() => {
    if (closing || !resolvedArtifact || !relationshipKnown || attachment)
      return;
    if (shouldCloseDetachedTask(artifactId, rawTarget, taskId)) {
      useEntityPanelStore.getState().close();
    }
  }, [
    artifactId,
    attachment,
    closing,
    rawTarget,
    resolvedArtifact,
    relationshipKnown,
    taskId,
  ]);

  const artifact = resolvedArtifact ? (attachment ?? resolvedArtifact) : null;
  const status = artifactPanelStatus(target, presentation, artifact != null);

  const panel = (
    <ArtifactInspectorPanel
      artifact={artifact}
      projectLabel={crossProjectLabel}
      status={status}
      closing={closing}
      onClose={() => {
        closeArtifact();
        const panels = usePanelFocusStore.getState();
        if (attachment && panels.stack.includes(TASK_DETAIL_PANEL_ID)) {
          panels.focus(TASK_DETAIL_PANEL_ID);
        }
      }}
      onExitAnimationEnd={onExitAnimationEnd}
      position={attachment ? "left-of-task" : "right"}
    />
  );

  if (target.kind === "project") {
    return (
      <VtbEntityScopeProvider value={target}>{panel}</VtbEntityScopeProvider>
    );
  }

  return panel;
}

function ArtifactPanelPresence() {
  const artifact = useEntityPanelStore((state) => state.artifact);
  const artifactRevision = useEntityPanelStore(
    (state) => state.artifactRevision
  );
  const lastArtifact = useRef<EntityArtifactSelection | null>(null);

  if (artifact) {
    lastArtifact.current = artifact;
  }

  useEffect(() => {
    if (!artifact) return;
    const panels = usePanelFocusStore.getState();
    if (panels.stack.includes(ARTIFACT_INSPECTOR_PANEL_ID)) {
      panels.focus(ARTIFACT_INSPECTOR_PANEL_ID);
    }
  }, [artifact, artifactRevision]);

  const { mounted, closing, onAnimationEnd } = usePanelExitTransition(
    artifact != null,
    180
  );
  const active = artifact ?? lastArtifact.current;
  if (!mounted || !active) return null;

  return (
    <ResolvedArtifactPanel
      key={`${projectTargetKey(active.target)}:${active.id}`}
      artifactId={active.id}
      target={active.target}
      closing={closing}
      onExitAnimationEnd={onAnimationEnd}
    />
  );
}

export function ArtifactPanelHost() {
  const generation = useProjectScopeGeneration();
  return <ArtifactPanelPresence key={generation} />;
}
