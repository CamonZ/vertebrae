import { DraftPanel, type DraftPanelExit } from "../panels/DraftPanel";
import { isProjectDraftTouched } from "./projectDraft";
import { ProjectFields } from "./ProjectFields";
import { useProjectForm } from "./useProjectForm";

export function AddProjectPanel({ closing, onExitAnimationEnd, onClose }: DraftPanelExit) {
  const form = useProjectForm();
  const { adding } = form;

  return (
    <DraftPanel
      exit={{ closing, onExitAnimationEnd }}
      draft={form.draft}
      touched={isProjectDraftTouched(form.draft) && !adding}
      heading={() => <h2 className="flex-1 text-secondary font-medium text-[var(--color-fg-mute)]">Add project</h2>}
      formLabel="Add project"
      formTestId="add-project-form"
      submit={{ ...form.submitButton, hint: `${form.submitHint} · Esc to cancel` }}
      testId="add-project-panel"
      onSubmit={form.submit}
      onLeave={() => { if (!adding) onClose(); }}
    >
      <div className="pt-2">
        <ProjectFields form={form} />
      </div>
    </DraftPanel>
  );
}
