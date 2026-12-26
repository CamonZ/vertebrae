import { useEffect, useRef } from "react";
import { FixError } from "../../machineSetup/FixParts";
import { Button } from "../atoms/Button";
import { useHomeDirectory } from "../ProjectSwitcher/useHomeDirectory";
import { Field, TextField } from "../StepPanel/fields";
import { FolderPath } from "./FolderPath";
import { nameHelp, nameProblem, projectName, projectPrefix, withName, withPrefix } from "./projectDraft";
import { backendPrefixError, prefixFieldError, prefixHelp } from "./ticketPrefix";
import type { ProjectForm } from "./useProjectForm";

interface ProjectFieldsProps {
  form: ProjectForm;
  focusKey?: string | undefined;
}

function FolderField({ form, home, focusKey }: ProjectFieldsProps & { home: string | null }) {
  const { path } = form.draft;
  const chooseRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    chooseRef.current?.focus();
  }, [focusKey]);

  return (
    <Field
      label="Folder"
      help="Vertebrae keeps its records outside this folder and never changes your files when you add it."
      error={form.folderError}
    >
      {({ id, describedBy }) => (
        <div className="flex min-w-0 items-center gap-3">
          <Button
            ref={chooseRef}
            id={id}
            type="button"
            aria-label={path ? `Change folder, current: ${path}` : "Choose folder"}
            aria-describedby={describedBy}
            onClick={() => { void form.chooseFolder(); }}
            data-testid="add-project-folder"
          >
            {path ? "Change…" : "Choose folder…"}
          </Button>
          {path && <FolderPath path={path} home={home} />}
        </div>
      )}
    </Field>
  );
}

function PrefixField({ form }: { form: ProjectForm }) {
  const { draft, existing, error, edit } = form;
  const prefix = projectPrefix(draft, existing);
  const { error: problem, errorRole } = prefixFieldError(prefix, error);

  return (
    <TextField
      label="Ticket prefix"
      value={prefix}
      mono
      readOnly={Boolean(existing?.key_prefix)}
      help={problem ? undefined : prefixHelp(prefix, existing)}
      error={problem}
      errorRole={errorRole}
      onChange={(typed) => { edit((current) => withPrefix(current, typed)); }}
    />
  );
}

export function ProjectFields({ form, focusKey }: ProjectFieldsProps) {
  const { draft, check, existing, adding, error, edit, submit } = form;
  const home = useHomeDirectory();
  const name = projectName(draft);
  const prefixError = backendPrefixError(error);

  return (
    <fieldset disabled={adding} className="flex min-w-0 flex-col gap-5">
      <FolderField form={form} home={home} focusKey={focusKey} />

      {draft.path && (
        <>
          <TextField
            label="Name"
            autoFocus
            value={name}
            help={nameHelp(check, name.trim(), existing)}
            error={nameProblem(draft, check, home)}
            onChange={(typed) => { edit((current) => withName(current, typed)); }}
          />

          <PrefixField form={form} />
        </>
      )}

      {error && !prefixError && <FixError message={error} onRetry={submit} />}
    </fieldset>
  );
}
