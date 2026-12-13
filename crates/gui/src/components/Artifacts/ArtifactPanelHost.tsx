import { useEffect, useRef } from "react";
import type { ProjectScope } from "../../bindings";
import { useArtifactPresentation } from "../../hooks/useArtifactPresentation";
import { usePanelExitTransition } from "../../hooks/usePanelExitTransition";
import { useTaskArtifacts } from "../../hooks/useTaskArtifacts";
import {
  entityPanelScopeKey,
  sameEntityPanelScope,
  selectionEntityScope,
  TASK_DETAIL_PANEL_ID,
  useEntityPanelStore,
  type EntityPanelScope,
} from "../../stores/entityPanelStore";
import { usePanelFocusStore } from "../../stores/panelFocusStore";
import { useProjectScopeGeneration } from "../../stores/projectSelection";
import { VtbEntityScopeProvider } from "../shared/vtbEntityScope";
import { ArtifactInspectorPanel } from "./ArtifactInspectorPanel";

interface ResolvedArtifactPanelProps {
  artifactId: string;
  scope: EntityPanelScope;
  closing: boolean;
  onExitAnimationEnd: ReturnType<
    typeof usePanelExitTransition
  >["onAnimationEnd"];
}

function taskScopeForPanel(
  scope: EntityPanelScope | null
): ProjectScope | null | undefined {
  if (!scope || scope.kind === "selected") return undefined;
  return scope.kind === "project" ? scope.scope : null;
}

function artifactPanelStatus(
  scope: EntityPanelScope,
  presentation: ReturnType<typeof useArtifactPresentation>,
  hasArtifact: boolean
) {
  if (scope.kind === "unavailable") {
    return (
      <p role="alert">
        This conversation is not associated with an available project.
      </p>
    );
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

  if (presentation.isLoading) {
    return <p role="status">Loading artifact…</p>;
  }

  if (!hasArtifact) {
    return (
      <p role="alert">
        This artifact is missing or unavailable in the active project.
      </p>
    );
  }

  return null;
}

function shouldCloseDetachedTask(
  artifactId: string,
  scope: EntityPanelScope,
  taskId: string | null
): boolean {
  const state = useEntityPanelStore.getState();

  return (
    state.artifactId === artifactId &&
    sameEntityPanelScope(state.artifactScope, scope) &&
    state.selection?.type === "task" &&
    state.selection.taskId === taskId &&
    sameEntityPanelScope(selectionEntityScope(state.selection), scope)
  );
}

function ResolvedArtifactPanel({
  artifactId,
  scope,
  closing,
  onExitAnimationEnd,
}: ResolvedArtifactPanelProps) {
  const taskSelection = useEntityPanelStore((state) =>
    state.selection?.type === "task" ? state.selection : null
  );
  const closeArtifact = useEntityPanelStore((state) => state.closeArtifact);

  const taskPanelScope = taskSelection
    ? selectionEntityScope(taskSelection)
    : null;
  const sameTaskScope =
    taskSelection != null &&
    taskPanelScope != null &&
    sameEntityPanelScope(taskPanelScope, scope);
  const taskId = sameTaskScope ? taskSelection.taskId : null;
  const taskScope = taskScopeForPanel(taskPanelScope);

  const presentation = useArtifactPresentation(artifactId, scope);
  const resolvedArtifact =
    scope.kind !== "unavailable" && presentation.isSuccess
      ? presentation.data
      : null;
  const taskArtifacts = useTaskArtifacts(taskId, taskScope);
  const relationshipKnown =
    taskId != null && !taskArtifacts.isLoading && !taskArtifacts.error;
  const attachment = relationshipKnown
    ? taskArtifacts.artifacts.find((artifact) => artifact.id === artifactId)
    : undefined;

  useEffect(() => {
    if (closing || !resolvedArtifact || !relationshipKnown || attachment)
      return;
    if (shouldCloseDetachedTask(artifactId, scope, taskId)) {
      useEntityPanelStore.getState().close();
    }
  }, [
    artifactId,
    attachment,
    closing,
    resolvedArtifact,
    relationshipKnown,
    scope,
    taskId,
  ]);

  const artifact = resolvedArtifact ? (attachment ?? resolvedArtifact) : null;
  const status = artifactPanelStatus(scope, presentation, artifact != null);

  const panel = (
    <ArtifactInspectorPanel
      artifact={artifact}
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

  if (scope.kind === "project") {
    return (
      <VtbEntityScopeProvider value={{ kind: "project", scope: scope.scope }}>
        {panel}
      </VtbEntityScopeProvider>
    );
  }

  return panel;
}

function ArtifactPanelPresence() {
  const artifactId = useEntityPanelStore((state) => state.artifactId);
  const artifactScope = useEntityPanelStore((state) => state.artifactScope);
  const lastArtifact = useRef<{ id: string; scope: EntityPanelScope } | null>(
    null
  );

  if (artifactId) {
    lastArtifact.current = { id: artifactId, scope: artifactScope };
  }

  const { mounted, closing, onAnimationEnd } = usePanelExitTransition(
    artifactId != null,
    180
  );
  const active = artifactId
    ? { id: artifactId, scope: artifactScope }
    : lastArtifact.current;

  if (!mounted || !active) return null;

  return (
    <ResolvedArtifactPanel
      key={`${entityPanelScopeKey(active.scope)}:${active.id}`}
      artifactId={active.id}
      scope={active.scope}
      closing={closing}
      onExitAnimationEnd={onAnimationEnd}
    />
  );
}

export function ArtifactPanelHost() {
  const generation = useProjectScopeGeneration();
  return <ArtifactPanelPresence key={generation} />;
}
