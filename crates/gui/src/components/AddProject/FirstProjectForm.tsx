import { useLocation } from "react-router-dom";
import { DraftForm, DraftSubmit } from "../panels/DraftForm";
import { ProjectFields } from "./ProjectFields";
import { useProjectForm } from "./useProjectForm";

export function FirstProjectForm() {
  const form = useProjectForm();
  const { key: visit } = useLocation();

  return (
    <DraftForm label="Add project" className="flex max-w-xl flex-col gap-6" testId="add-project-form" onSubmit={form.submit}>
      <ProjectFields form={form} focusKey={visit} />

      <div className="flex items-center gap-3">
        <DraftSubmit {...form.submitButton} />
        <span className="text-meta text-[var(--color-fg-faint)]">{form.submitHint}</span>
      </div>
    </DraftForm>
  );
}
