import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { errorMessage } from "../../query";
import {
  backendProject,
  canAddProject,
  EMPTY_PROJECT_DRAFT,
  projectName,
  ticketNumbering,
  withFolder,
  type ProjectDraft,
} from "./projectDraft";
import { useAddProject } from "./useAddProject";
import { useBackendProjects } from "./useBackendProjects";
import { useProjectNameCheck } from "./useProjectNameCheck";

export function useProjectForm() {
  const [draft, setDraft] = useState<ProjectDraft>(EMPTY_PROJECT_DRAFT);
  const [pickerError, setPickerError] = useState<string | null>(null);

  const { adding, error, add, clearError } = useAddProject();
  const { data: check, error: folderError } = useProjectNameCheck(draft);
  const existing = backendProject(useBackendProjects(), check);

  const reopening = check?.status === "already_added";
  const ready = canAddProject(draft, check, existing);

  const edit = (change: (current: ProjectDraft) => ProjectDraft) => {
    setDraft(change);
    setPickerError(null);
    clearError();
  };

  const chooseFolder = async () => {
    try {
      const path = await open({ directory: true, multiple: false, title: "Choose a project folder" });
      if (path) edit((current) => withFolder(current, path));
    } catch (cause) {
      setPickerError(errorMessage(cause));
    }
  };

  const submit = () => {
    if (draft.path === null || !ready) return;

    void add(draft.path, projectName(draft).trim(), ticketNumbering(draft, existing));
  };

  return {
    draft,
    check,
    existing,
    adding,
    error,
    folderError: pickerError ?? (folderError ? errorMessage(folderError) : undefined),
    edit,
    chooseFolder,
    submit,
    submitButton: {
      label: reopening ? "Open project" : "Add project",
      busy: adding,
      disabled: !ready,
      testId: "add-project-submit",
    },
    submitHint: `⌘↵ to ${reopening ? "open" : "add"}`,
  };
}

export type ProjectForm = ReturnType<typeof useProjectForm>;
