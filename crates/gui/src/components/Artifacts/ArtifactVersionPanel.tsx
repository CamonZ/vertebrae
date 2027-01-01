import type { ArtifactRevision } from "../../bindings";
import {
  useArtifactVersion,
  useStepEvidence,
  type HistoryRead,
} from "../../hooks/useRunHistory";
import { sameProjectTarget } from "../../query/projectTarget";
import type { ArtifactVersionSelection } from "../../stores/panels";
import { useUIStore } from "../../stores/uiStore";
import { formatDateTime } from "../../utils/formatDateTime";
import { IdChip } from "../shared/HearthPrimitives";
import { useCrossProjectLabel, VtbEntityScopeProvider } from "../shared/vtbEntityScope";
import { ArtifactInspectorFrame, ReadOnlyDocument } from "./ArtifactInspectorPanel";
import { ProjectLabel } from "./ArtifactPanelHeader";
import { ArtifactPreviewBody } from "./ArtifactPreviewBody";
import { presentationFor } from "./artifactFormat";

interface ArtifactVersionPanelProps {
  selection: ArtifactVersionSelection;
  closing: boolean;
  onExitAnimationEnd: (event: { target: EventTarget; currentTarget: EventTarget }) => void;
}

function VersionBody({ version }: { version: HistoryRead<ArtifactRevision> }) {
  switch (version.status) {
    case "loading":
      return <p role="status">Loading artifact version…</p>;
    case "failed":
      return (
        <div role="alert">
          Could not load this artifact version.{" "}
          <button type="button" className="underline" onClick={version.retry}>
            Retry version
          </button>
        </div>
      );
    case "ready": {
      const { artifact_id, filename, body } = version.data;

      return (
        <ArtifactPreviewBody
          artifact={{ id: artifact_id, filename, body, metadata: presentationFor(filename) }}
        />
      );
    }
  }
}

/** One artifact version as a step wrote it. It has no editor, because history never changes. */
export function ArtifactVersionPanel({
  selection: { id, source, target },
  closing,
  onExitAnimationEnd,
}: ArtifactVersionPanelProps) {
  const { scope } = target;
  const version = useArtifactVersion(scope, id, source);
  const evidence = useStepEvidence({ scope, runId: source.runId }, source.executionId);
  const execution = evidence.status === "ready" ? evidence.data.execution : null;

  const projectLabel = useCrossProjectLabel(target);
  const closeArtifact = useUIStore((state) => state.closeArtifact);
  const besideTask = useUIStore(
    ({ project: { selection } }) =>
      selection?.type === "task" && sameProjectTarget(selection.target, target)
  );

  const written = version.status === "ready" ? version.data : null;
  const attempt = execution && execution.attempt > 1 ? `, attempt ${String(execution.attempt)}` : "";

  return (
    <VtbEntityScopeProvider value={target}>
      <ArtifactInspectorFrame
        paneView={`${id}@${String(source.revision)}`}
        closing={closing}
        onClose={closeArtifact}
        onExitAnimationEnd={onExitAnimationEnd}
        position={besideTask ? "left-of-task" : "right"}
      >
        <ReadOnlyDocument
          title={written?.filename ?? "Artifact version"}
          metadata={
            <>
              <ProjectLabel label={projectLabel} />
              <span data-testid="artifact-version">Version {source.revision}</span>
              <span className="inline-flex items-center gap-1">
                Written by {execution ? `${execution.step_name}${attempt}` : "step"}
                <IdChip id={source.executionId} kind="step execution" />
              </span>
              {written && <time dateTime={written.written_at}>{formatDateTime(written.written_at)}</time>}
            </>
          }
          onClose={closeArtifact}
        >
          <VersionBody version={version} />
        </ReadOnlyDocument>
      </ArtifactInspectorFrame>
    </VtbEntityScopeProvider>
  );
}
