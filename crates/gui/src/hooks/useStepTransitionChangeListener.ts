import { useRetainedEventListener } from "./useRetainedEventListener";
import { isSelectedProject } from "../stores/projectSelection";
import type { StepTransitionChangedEvent } from "../bindings";
import { applyStepTransitionToQueryCache } from "../query";

/** Options for the step transition change listener hook */
interface UseStepTransitionChangeListenerOptions {
  /** Called after the per-step cache is updated for a transition change */
  onStepTransitionChange?: (event: StepTransitionChangedEvent) => void;
  /** Whether the listener is enabled (default: true) */
  enabled?: boolean;
}

/**
 * Hook that listens to StepTransitionChangedEvent from Tauri and applies the
 * edge to the source step's `steps.byId` entry (`transitions_to` and
 * `transition_sessions`), then notifies the optional consumer.
 *
 * @param options - Configuration options for the listener
 */
export function useStepTransitionChangeListener(
  options: UseStepTransitionChangeListenerOptions = {}
) {
  const { onStepTransitionChange, enabled = true } = options;

  useRetainedEventListener(
    "stepTransitionChangedEvent",
    (payload) => {
      const { scope } = payload;

      const { transition_id, change_type } = payload;

      console.debug(
        `[StepTransitionChangeListener] Received ${change_type} event for transition ${transition_id.slice(0, 6)}`
      );

      applyStepTransitionToQueryCache(payload, scope);

      if (isSelectedProject(scope) && onStepTransitionChange) {
        onStepTransitionChange(payload);
      }
    },
    enabled
  );
}
