import type { ArtifactVersion, ExecutionStatus, ProjectScope } from "../../../bindings";
import { useStepEvidence } from "../../../hooks/useRunHistory";
import { projectTargetForScope } from "../../../query/projectTarget";
import { useUIStore } from "../../../stores/uiStore";
import { formatDateTime } from "../../../utils/formatDateTime";
import { Icon } from "../../atoms/Icon";
import { OverflowMenu } from "../../molecules/OverflowMenu";

interface StepArtifactsMenuProps {
  scope: ProjectScope;
  runId: string;
  executionId: string;
}

export function WrittenVersions({
  scope,
  runId,
  executionId,
  versions,
}: StepArtifactsMenuProps & { versions: readonly ArtifactVersion[] }) {
  const openArtifactVersion = useUIStore((state) => state.openArtifactVersion);
  const count = `${String(versions.length)} ${versions.length === 1 ? "artifact" : "artifacts"}`;

  return (
    <OverflowMenu
      label={`Wrote ${count}`}
      triggerTitle="Open an artifact as this step wrote it"
      triggerClassName="run-meta-trigger"
      trigger={
        <>
          Wrote {count}
          <Icon size="xs"><path d="m6 9 6 6 6-6" /></Icon>
        </>
      }
      align="start"
      testId="step-artifacts"
      items={versions.map(({ artifact_id, revision, filename, written_at }) => ({
        key: artifact_id,
        label: `${filename} · version ${String(revision)}`,
        title: `Written ${formatDateTime(written_at)}`,
        onSelect: () => {
          openArtifactVersion({
            kind: "version",
            id: artifact_id,
            source: { kind: "execution", runId, executionId, revision },
            target: projectTargetForScope(scope),
          });
        },
      }))}
    />
  );
}

/** A running step may still write an artifact. */
export const isStillRunning = (status: ExecutionStatus) =>
  status === "in_progress" || status === "cancelling";

/** A finished step without evidence may have written nothing, or predate the record. */
function NothingRecorded({ status }: { status: ExecutionStatus }) {
  if (isStillRunning(status)) return null;

  return (
    <span
      className="step-artifacts-note"
      title="Either this step wrote no artifact, or it ran before artifact versions were recorded."
    >
      No artifact recorded
    </span>
  );
}

/** The artifact versions one step execution wrote, or that none were recorded. */
export function StepArtifactsMenu({ scope, runId, executionId }: StepArtifactsMenuProps) {
  const evidence = useStepEvidence({ scope, runId }, executionId);
  if (evidence.status === "loading") return null;

  if (evidence.status === "ready") {
    const { artifacts, execution } = evidence.data;

    if (artifacts.state === "recorded")
      return <WrittenVersions scope={scope} runId={runId} executionId={executionId} versions={artifacts.value} />;
    if (artifacts.state === "not_applicable") return null;
    if (evidence.staleReason === null) return <NothingRecorded status={execution.status} />;
  }

  return (
    <span className="step-artifacts-note">
      Could not load artifacts.{" "}
      <button type="button" className="underline" onClick={evidence.retry}>Retry</button>
    </span>
  );
}
