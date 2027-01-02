import type { SavedProject } from "../../bindings";
import { FixError } from "../../machineSetup/FixParts";
import { FolderPath } from "../AddProject/FolderPath";
import { prefixFieldError } from "../AddProject/ticketPrefix";
import { ProjectRequirements } from "../Requirements/ProjectRequirements";
import { DraftPanel, type DraftPanelExit } from "../panels/DraftPanel";
import { useHomeDirectory } from "../ProjectSwitcher/useHomeDirectory";
import { TextField } from "../StepPanel/fields";
import { ConfirmNumbering } from "./ConfirmNumbering";
import { isPrefixLocked, numberingHelp } from "./numbering";
import { useProjectNumbering, type ProjectNumberingForm } from "./useProjectNumbering";

function PrefixSection({ form }: { form: ProjectNumberingForm }) {
  const { numbering, prefix, confirming, loadError, saveError } = form;

  if (loadError) return <FixError message={loadError} onRetry={form.retry} />;
  if (!numbering) return <p role="status" className="text-secondary text-[var(--color-fg-mute)]">Loading ticket prefix…</p>;

  const locked = isPrefixLocked(numbering);
  const { error, errorRole, isRemote } = prefixFieldError(prefix, saveError);

  return (
    <fieldset disabled={form.saving} className="flex min-w-0 flex-col gap-4">
      <TextField
        label="Ticket prefix"
        value={prefix}
        autoFocus={!locked}
        readOnly={locked}
        help={error || confirming ? undefined : numberingHelp(numbering, prefix)}
        error={error}
        errorRole={errorRole}
        onChange={form.edit}
      />

      {confirming && (
        <ConfirmNumbering prefix={prefix} count={numbering.ticket_count} onConfirm={form.save} onCancel={form.cancelConfirm} />
      )}
      {saveError && !isRemote && <FixError message={saveError} />}
    </fieldset>
  );
}

function submitFor({ numbering, change, confirming, saving, saved }: ProjectNumberingForm) {
  if (!numbering || isPrefixLocked(numbering)) return null;

  return {
    label: "Save prefix",
    hint: saved && change === "none" ? "Prefix saved" : "⌘↵ to save · Esc to cancel",
    busy: saving,
    disabled: change === "none" || confirming,
    testId: "project-prefix-save",
  };
}

export function ProjectPanel({ project, closing, onExitAnimationEnd, onClose }: DraftPanelExit & { project: SavedProject }) {
  const home = useHomeDirectory();
  const form = useProjectNumbering(project);

  return (
    <DraftPanel
      exit={{ closing, onExitAnimationEnd }}
      draft={form.draft}
      touched={form.edited && !form.saving}
      heading={() => <h2 className="min-w-0 flex-1 truncate text-content font-semibold text-[var(--color-fg)]">{project.slug}</h2>}
      closeLabel="Close project"
      formLabel={`Project ${project.slug}`}
      submit={submitFor(form)}
      testId="project-panel"
      onSubmit={form.submit}
      onLeave={onClose}
    >
      <div className="flex flex-col gap-5 pt-2">
        <div className="flex min-w-0 flex-col gap-1">
          <span className="text-secondary text-[var(--color-fg-mute)]">Folder</span>
          <FolderPath path={project.path} home={home} />
        </div>

        <PrefixSection form={form} />
        <ProjectRequirements projectId={project.project_id} />
      </div>
    </DraftPanel>
  );
}
