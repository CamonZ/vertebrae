import type { KeyboardEvent, ReactNode } from "react";
import {
  SELECTED_PROJECT_TARGET,
  type ProjectTarget,
} from "../../query/projectTarget";
import { ARTIFACT_INSPECTOR_PANEL_ID } from "../../stores/panels";
import {
  ARTIFACT_SAVE_SHORTCUT,
  matchesExactChatShortcut,
} from "../ChatWindow/chatShortcuts";
import { UnsavedChangesDialog } from "../ChatWindow/workspace/UnsavedChangesDialog";
import { SegmentedControl } from "../molecules/SegmentedControl";
import {
  CloseIcon,
  FloatingDetailPanel,
  IconButton,
  PanelHeader,
  WidePanelButton,
} from "../panels";
import { ArtifactEditor } from "./ArtifactEditor";
import {
  DocumentMetadata,
  DraftTitle,
  FileTitle,
  ProjectLabel,
  SaveButton,
} from "./ArtifactPanelHeader";
import { ArtifactPreviewBody } from "./ArtifactPreviewBody";
import type { ArtifactSubject } from "./artifactSave";
import {
  saveFromPanel,
  useArtifactEditing,
  type ArtifactMode,
} from "./useArtifactEditing";

const MODES = [
  { value: "view", label: "View" },
  { value: "edit", label: "Edit" },
] as const;

interface ArtifactInspectorPanelProps {
  subject: ArtifactSubject | null;
  target?: ProjectTarget;
  projectLabel?: string | null;
  status?: ReactNode;
  closing?: boolean;
  onClose: () => void;
  onExitAnimationEnd: (event: {
    target: EventTarget;
    currentTarget: EventTarget;
  }) => void;
  position?: "right" | "left-of-task";
}

function ArtifactDocument({
  subject,
  target,
  projectLabel,
  onClose,
}: {
  subject: ArtifactSubject;
  target: ProjectTarget;
  projectLabel: string | null | undefined;
  onClose: () => void;
}) {
  const editing = useArtifactEditing(subject, target);
  const editable = editing.mode === "edit";
  const title =
    subject.kind === "draft"
      ? editing.filename.trim() || "New artifact"
      : (subject.artifact.logical_name ?? subject.artifact.filename);

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    if (!editable || !matchesExactChatShortcut(event, ARTIFACT_SAVE_SHORTCUT))
      return;

    event.preventDefault();
    void saveFromPanel(subject, editing, target);
  };

  return (
    <div
      className="flex h-full min-h-0 flex-col"
      data-testid="artifact-inspector-content"
      onKeyDown={onKeyDown}
    >
      <PanelHeader
        title={
          subject.kind === "draft" ? (
            <DraftTitle editing={editing} />
          ) : (
            <FileTitle label={title} />
          )
        }
        metadata={
          <DocumentMetadata
            subject={subject}
            editing={editing}
            projectLabel={projectLabel}
          />
        }
        controls={
          <>
            {subject.kind === "file" && (
              <SegmentedControl<ArtifactMode>
                ariaLabel="Artifact mode"
                options={MODES}
                value={editing.mode}
                onChange={editing.changeMode}
              />
            )}
            {editable && (
              <SaveButton subject={subject} editing={editing} target={target} />
            )}
            <WidePanelButton />
            <IconButton
              onClick={onClose}
              ariaLabel="Close artifact inspector"
              testId="artifact-inspector-close"
            >
              <CloseIcon />
            </IconButton>
          </>
        }
      />

      {editing.error && (
        <p role="alert" className="artifact-inspector-error">
          {editing.error}
        </p>
      )}

      <div
        className="artifact-inspector-body min-h-0 flex-1 overflow-y-auto p-4"
        data-mode={editing.mode}
      >
        {editable ? (
          <ArtifactEditor
            key={editing.revision}
            format={editing.format}
            filename={editing.filename}
            body={editing.body}
            problem={editing.problem}
            onChange={editing.setBody}
          />
        ) : (
          subject.kind === "file" && (
            <ArtifactPreviewBody artifact={subject.artifact} />
          )
        )}
      </div>

      <UnsavedChangesDialog
        paths={editing.leave ? [title] : null}
        busy={editing.saving}
        problem={editing.blocker}
        onSave={() => {
          void editing.saveAndLeave();
        }}
        onDiscard={editing.discardAndLeave}
        onCancel={editing.stayAndEdit}
      />
    </div>
  );
}

function StatusDocument({
  status,
  projectLabel,
  onClose,
}: {
  status: ReactNode;
  projectLabel: string | null | undefined;
  onClose: () => void;
}) {
  return (
    <div
      className="flex h-full min-h-0 flex-col"
      data-testid="artifact-inspector-content"
    >
      <PanelHeader
        title={<FileTitle label="Artifact" />}
        metadata={projectLabel && <ProjectLabel label={projectLabel} />}
        controls={
          <IconButton
            onClick={onClose}
            ariaLabel="Close artifact inspector"
            testId="artifact-inspector-close"
          >
            <CloseIcon />
          </IconButton>
        }
      />

      <div className="artifact-inspector-body min-h-0 flex-1 overflow-y-auto p-4">
        {status}
      </div>
    </div>
  );
}

export function ArtifactInspectorPanel({
  subject,
  target = SELECTED_PROJECT_TARGET,
  projectLabel,
  status,
  closing = false,
  onClose,
  onExitAnimationEnd,
  position,
}: ArtifactInspectorPanelProps) {
  return (
    <FloatingDetailPanel
      panelId={ARTIFACT_INSPECTOR_PANEL_ID}
      paneView={subject?.kind === "file" ? subject.artifact.id : undefined}
      widthStorageKey="artifact-inspector-panel-width"
      closing={closing}
      onExitAnimationEnd={onExitAnimationEnd}
      onClose={onClose}
      className="tasks-v2"
      testId="artifact-inspector-panel"
      position={position}
      aboveChat={position === "left-of-task" && !closing}
    >
      {subject && !status ? (
        <ArtifactDocument
          subject={subject}
          target={target}
          projectLabel={projectLabel}
          onClose={onClose}
        />
      ) : (
        <StatusDocument
          status={status}
          projectLabel={projectLabel}
          onClose={onClose}
        />
      )}
    </FloatingDetailPanel>
  );
}
