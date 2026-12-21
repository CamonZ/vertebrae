import {
  setConversationScope,
  useShowsAllProjects,
} from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { useStartAddProject } from "../AddProject/useStartAddProject";
import { returnToProject } from "./projectActivation";
import { ProjectPickerDialog } from "./ProjectPickerDialog";
import {
  defaultSwitchIndex,
  isCurrentEntry,
  isCurrentProject,
  type PickerEntry,
} from "./projectSwitcherModel";
import { SwitcherFooter } from "./SwitcherFooter";
import { useActivateProject } from "./useActivateProject";

interface ProjectSwitcherDialogProps {
  anchor: HTMLElement | null;
  currentPath: string | null;
  onClose: () => void;
}

export function ProjectSwitcherDialog({
  anchor,
  currentPath,
  onClose,
}: ProjectSwitcherDialogProps) {
  const activate = useActivateProject();
  const startAddProject = useStartAddProject();
  const openProject = useUIStore((state) => state.openProject);
  const allProjects = useShowsAllProjects();
  const isCurrent = (entry: PickerEntry) =>
    isCurrentEntry(entry, currentPath, allProjects);

  async function choose(entry: PickerEntry) {
    if (entry.kind === "all") {
      setConversationScope("all");
      onClose();
      return null;
    }

    if (isCurrentProject(entry.project, currentPath)) {
      if (allProjects) returnToProject(entry.project);
      onClose();
      return null;
    }

    const result = await activate(entry.project);
    if (result.status === "error") return result.message;

    onClose();
    return null;
  }

  return (
    <ProjectPickerDialog
      anchor={anchor}
      label="Switch project"
      testId="project-switcher"
      offersAllProjects
      isCurrent={isCurrent}
      defaultIndex={(entries, query) =>
        defaultSwitchIndex(entries, query, isCurrent)
      }
      onChoose={choose}
      onShowDetails={(project) => {
        onClose();
        openProject(project);
      }}
      onClose={onClose}
      footer={
        <SwitcherFooter
          onAddProject={() => {
            onClose();
            void startAddProject();
          }}
        />
      }
    />
  );
}
