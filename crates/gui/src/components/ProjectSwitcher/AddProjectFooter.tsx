import type { AddProjectState } from "./useAddProject";

export function AddProjectFooter({
  state,
  pick,
  retry,
}: {
  state: AddProjectState;
  pick: () => void;
  retry: () => void;
}) {
  const adding = state.status === "adding";

  return (
    <div className="project-switcher-foot">
      {state.status === "error" && (
        <div
          role="alert"
          data-testid="project-switcher-add-error"
          className="project-switcher-error"
        >
          <span>{state.message}</span>
          {state.path && (
            <button
              type="button"
              className="project-switcher-retry"
              onClick={retry}
              data-testid="project-switcher-add-retry"
            >
              Retry
            </button>
          )}
        </div>
      )}

      <div className="cmdk-foot">
        <button
          type="button"
          className="project-switcher-add"
          onClick={pick}
          disabled={adding}
          data-testid="project-switcher-add"
        >
          <span aria-hidden="true">+</span>
          {adding ? "Adding project…" : "Add project…"}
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
    </div>
  );
}
