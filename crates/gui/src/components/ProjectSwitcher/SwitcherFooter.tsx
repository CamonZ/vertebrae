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

      <span aria-hidden="true">
        <kbd className="cmdk-kbd">↑</kbd>
        <kbd className="cmdk-kbd">↓</kbd> navigate
      </span>

      <span aria-hidden="true">
        <kbd className="cmdk-kbd">↵</kbd> switch
      </span>

      <span aria-hidden="true">
        <kbd className="cmdk-kbd">esc</kbd> close
      </span>
    </div>
  );
}
