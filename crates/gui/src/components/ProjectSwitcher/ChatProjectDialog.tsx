import { PickerKeyHints } from "./PickerKeyHints";
import { recordProjectUse } from "./projectActivation";
import { ProjectPickerDialog } from "./ProjectPickerDialog";
import {
  defaultChatProjectIndex,
  type PickerEntry,
  type SwitcherProject,
} from "./projectSwitcherModel";

const neverCurrent = () => false;

export function ChatProjectDialog({
  anchor,
  currentPath,
  onChoose,
  onClose,
}: {
  anchor: HTMLElement | null;
  currentPath: string | null;
  onChoose: (project: SwitcherProject) => void;
  onClose: () => void;
}) {
  function choose(entry: PickerEntry) {
    if (entry.kind === "project") {
      recordProjectUse(entry.project.slug);
      onChoose(entry.project);
    }

    return Promise.resolve(null);
  }

  return (
    <ProjectPickerDialog
      anchor={anchor}
      label="Choose a project for the new conversation"
      command="New conversation in"
      testId="chat-project-picker"
      isCurrent={neverCurrent}
      defaultIndex={(entries, _query, uses) =>
        defaultChatProjectIndex(entries, uses, currentPath)
      }
      onChoose={choose}
      onClose={onClose}
      footer={
        <div className="cmdk-foot">
          <PickerKeyHints action="start" />
        </div>
      }
    />
  );
}
