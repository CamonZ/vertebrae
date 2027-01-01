import { useUIStore } from "../../stores/uiStore";
import { useEffect, useRef } from "react";
import { useArtifactPresentation } from "../../hooks/useArtifactPresentation";
import { usePanelExitTransition } from "../../hooks/usePanelExitTransition";
import { useTaskArtifacts } from "../../hooks/useTaskArtifacts";
import {
  sameProjectTarget,
  SELECTED_PROJECT_TARGET,
  type ProjectTarget,
} from "../../query/projectTarget";
import {
  ARTIFACT_INSPECTOR_PANEL_ID,
  TASK_DETAIL_PANEL_ID,
  artifactSelectionKey,
  sameArtifactSelection,
  type ArtifactFileSelection,
  type EntityArtifactSelection,
} from "../../stores/panels";
import { useProjectScopeGeneration } from "../../stores/projectSelection";
import {
  useCrossProjectLabel,
  useResolvedProjectTarget,
  VtbEntityScopeProvider,
} from "../shared/vtbEntityScope";
import { ArtifactInspectorPanel } from "./ArtifactInspectorPanel";
import { ArtifactVersionPanel } from "./ArtifactVersionPanel";

interface ResolvedArtifactPanelProps {
  selection: ArtifactFileSelection;
  closing: boolean;
  onExitAnimationEnd: ReturnType<
    typeof usePanelExitTransition
  >["onAnimationEnd"];
}

function projectStatus(target: ProjectTarget) {
  if (target.kind === "unavailable") {
    return (
      <p role="alert">
        This conversation is not associated with an available project.
      </p>
    );
  }

  if (target.kind === "loading") {
    return <p role="status">Loading artifact…</p>;
  }

  return null;
}

function artifactPanelStatus(
  target: ProjectTarget,
  presentation: ReturnType<typeof useArtifactPresentation>,
  hasArtifact: boolean
) {
  const status = projectStatus(target);
  if (status) return status;

  if (presentation.isLoading) {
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
  artifact: ArtifactFileSelection,
  taskId: string | null
): boolean {
  const state = useUIStore.getState();

  return (
    sameArtifactSelection(state.project.artifact, artifact) &&
    state.project.selection?.type === "task" &&
    state.project.selection.taskId === taskId &&
    sameProjectTarget(state.project.selection.target, artifact.target)
  );
}

function ResolvedArtifactPanel({
  selection,
  closing,
  onExitAnimationEnd,
}: ResolvedArtifactPanelProps) {
  const { id: artifactId, source, target: rawTarget } = selection;
  const target = useResolvedProjectTarget(rawTarget);
  const crossProjectLabel = useCrossProjectLabel(target);
  const taskSelection = useUIStore((state) =>
    state.project.selection?.type === "task" ? state.project.selection : null
  );
  const closeArtifact = useUIStore((state) => state.closeArtifact);

  const sameTaskTarget =
    taskSelection != null && sameProjectTarget(taskSelection.target, rawTarget);
  const taskId = sameTaskTarget ? taskSelection.taskId : null;

  const presentation = useArtifactPresentation(artifactId, source, target);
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
    if (shouldCloseDetachedTask(selection, taskId)) {
      useUIStore.getState().close();
    }
  }, [
    attachment,
    closing,
    resolvedArtifact,
    relationshipKnown,
    selection,
    taskId,
  ]);

  // A run's reading keeps its own link, whatever the open task attaches.
  const shownAttachment = source.kind === "project" ? attachment : undefined;
  const artifact = resolvedArtifact ? (shownAttachment ?? resolvedArtifact) : null;
  const status = artifactPanelStatus(target, presentation, artifact != null);

  const panel = (
    <ArtifactInspectorPanel
      subject={artifact && { kind: "file", artifact }}
      source={source}
      target={target}
      projectLabel={crossProjectLabel}
      status={status}
      closing={closing}
      onClose={() => {
        closeArtifact();
        const panels = useUIStore.getState();
        if (attachment && panels.chrome.stack.includes(TASK_DETAIL_PANEL_ID)) {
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

interface DraftArtifactPanelProps {
  taskId: string | null;
  target: ProjectTarget;
  closing: boolean;
  onExitAnimationEnd: ResolvedArtifactPanelProps["onExitAnimationEnd"];
}

function DraftArtifactPanel({
  taskId,
  target: rawTarget,
  closing,
  onExitAnimationEnd,
}: DraftArtifactPanelProps) {
  const target = useResolvedProjectTarget(rawTarget);
  const crossProjectLabel = useCrossProjectLabel(target);
  const closeArtifact = useUIStore((state) => state.closeArtifact);
  const besideTask = useUIStore(
    (state) =>
      taskId !== null &&
      state.project.selection?.type === "task" &&
      state.project.selection.taskId === taskId &&
      sameProjectTarget(state.project.selection.target, rawTarget)
  );

  const panel = (
    <ArtifactInspectorPanel
      subject={{ kind: "draft", taskId }}
      target={target}
      projectLabel={crossProjectLabel}
      status={projectStatus(target)}
      closing={closing}
      onClose={closeArtifact}
      onExitAnimationEnd={onExitAnimationEnd}
      position={besideTask ? "left-of-task" : "right"}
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
  const artifact = useUIStore((state) => state.project.artifact);
  const artifactRevision = useUIStore(
    (state) => state.project.artifactRevision
  );
  const lastArtifact = useRef<EntityArtifactSelection | null>(null);

  if (artifact) {
    lastArtifact.current = artifact;
  }

  useEffect(() => {
    if (!artifact) return;
    const panels = useUIStore.getState();
    if (panels.chrome.stack.includes(ARTIFACT_INSPECTOR_PANEL_ID)) {
      panels.focus(ARTIFACT_INSPECTOR_PANEL_ID);
    }
  }, [artifact, artifactRevision]);

  const { mounted, closing, onAnimationEnd } = usePanelExitTransition(
    artifact != null,
    180
  );
  const active = artifact ?? lastArtifact.current;
  if (!mounted || !active) return null;

  if (active.kind === "draft") {
    return (
      <DraftArtifactPanel
        key={artifactSelectionKey(active)}
        taskId={active.taskId}
        target={active.target}
        closing={closing}
        onExitAnimationEnd={onAnimationEnd}
      />
    );
  }

  if (active.kind === "version") {
    return (
      <ArtifactVersionPanel
        key={artifactSelectionKey(active)}
        selection={active}
        closing={closing}
        onExitAnimationEnd={onAnimationEnd}
      />
    );
  }

  return (
    <ResolvedArtifactPanel
      key={artifactSelectionKey(active)}
      selection={active}
      closing={closing}
      onExitAnimationEnd={onAnimationEnd}
    />
  );
}

export function ArtifactPanelHost() {
  const generation = useProjectScopeGeneration();
  return <ArtifactPanelPresence key={generation} />;
}
