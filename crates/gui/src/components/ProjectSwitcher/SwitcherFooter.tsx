import { PickerKeyHints } from "./PickerKeyHints";

export function SwitcherFooter({ onAddProject }: { onAddProject: () => void }) {
  return (
    <div className="cmdk-foot project-switcher-foot">
      <button
        type="button"
        className="project-switcher-add"
        onClick={onAddProject}
        data-testid="project-switcher-add"
      >
        <span aria-hidden="true">+</span>
        Add project…
      </button>

      <PickerKeyHints action="switch" />
    </div>
  );
}
