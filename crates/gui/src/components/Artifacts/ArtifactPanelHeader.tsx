import type { Artifact, ArtifactLinkMetadata } from "../../bindings";
import type { LatestArtifactSource } from "../../query/artifactSource";
import type { ProjectTarget } from "../../query/projectTarget";
import { Button } from "../atoms/Button";
import {
  ARTIFACT_SAVE_SHORTCUT,
  shortcutTooltip,
} from "../ChatWindow/chatShortcuts";
import { IdChip } from "../shared/HearthPrimitives";
import { useCachedTaskKey } from "../../hooks/useCachedTaskKey";
import { presentationFor } from "./artifactFormat";
import type { ArtifactSubject } from "./artifactSave";
import { saveFromPanel, type ArtifactEditing } from "./useArtifactEditing";

function PresentationLabel({
  presentation,
}: {
  presentation: ArtifactLinkMetadata;
}) {
  return (
    <span>
      {presentation.content_kind} · {presentation.format}
    </span>
  );
}

function artifactLabel(artifact: Artifact) {
  return artifact.logical_name ?? artifact.filename;
}

export function FileTitle({ label }: { label: string }) {
  const slash = label.lastIndexOf("/");
  const folder = label.slice(0, slash + 1);
  const name = label.slice(slash + 1);

  return (
    <span
      data-testid="artifact-inspector-title"
      className="artifact-inspector-title"
      title={label}
    >
      {folder && <span className="artifact-inspector-folder">{folder}</span>}
      {name}
    </span>
  );
}

export function DraftTitle({ editing }: { editing: ArtifactEditing }) {
  return (
    <input
      autoFocus
      aria-label="Artifact name"
      data-testid="artifact-draft-name"
      data-focus-halo="none"
      className="artifact-draft-name"
      placeholder="notes.md"
      value={editing.filename}
      onChange={(event) => {
        editing.setFilename(event.target.value);
      }}
    />
  );
}

export function ProjectLabel({ label }: { label: string | null | undefined }) {
  if (!label) return null;

  return (
    <span
      data-testid="cross-project-indicator"
      className="font-mono text-[var(--color-accent)]"
    >
      {label}
    </span>
  );
}

function SourceLabel({ source }: { source: LatestArtifactSource }) {
  switch (source.kind) {
    case "project":
      return <span>Latest version</span>;
    case "run":
      return (
        <span className="inline-flex items-center gap-1">
          Latest version, linked by run
          <IdChip id={source.runId} kind="task run" />
        </span>
      );
  }
}

export function DocumentMetadata({
  subject,
  source,
  editing,
  projectLabel,
}: {
  subject: ArtifactSubject;
  source: LatestArtifactSource;
  editing: ArtifactEditing;
  projectLabel: string | null | undefined;
}) {
  const draftTaskKey = useCachedTaskKey(
    subject.kind === "draft" ? subject.taskId : null
  );
  if (subject.kind === "draft") {
    return (
      <>
        <ProjectLabel label={projectLabel} />
        <PresentationLabel presentation={presentationFor(editing.filename)} />
        {subject.taskId ? (
          <span className="inline-flex items-center gap-1">
            Attached to{" "}
            <IdChip
              id={subject.taskId}
              taskKey={draftTaskKey}
              kind="task"
              testId="artifact-draft-task"
            />
          </span>
        ) : (
          <span>Project artifact</span>
        )}
      </>
    );
  }

  const { artifact } = subject;
  const presentation = artifact.metadata;

  return (
    <>
      <ProjectLabel label={projectLabel} />
      {artifact.filename !== artifactLabel(artifact) && (
        <span className="font-mono">{artifact.filename}</span>
      )}
      {presentation && <PresentationLabel presentation={presentation} />}
      <SourceLabel source={source} />
      {editing.dirty && (
        <span data-testid="artifact-unsaved">Unsaved changes</span>
      )}
    </>
  );
}

export function SaveButton({
  subject,
  editing,
  target,
}: {
  subject: ArtifactSubject;
  editing: ArtifactEditing;
  target: ProjectTarget;
}) {
  const label = subject.kind === "draft" ? "Create artifact" : "Save";

  return (
    <Button
      size="sm"
      variant="primary"
      loading={editing.saving}
      disabled={!editing.dirty || editing.blocker !== null}
      title={editing.blocker ?? shortcutTooltip(label, ARTIFACT_SAVE_SHORTCUT)}
      data-testid="artifact-save"
      onClick={() => {
        void saveFromPanel(subject, editing, target);
      }}
    >
      {label}
    </Button>
  );
}
