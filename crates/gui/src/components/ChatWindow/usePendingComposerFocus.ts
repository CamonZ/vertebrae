import { useChatStore } from "../../stores/chatStore";

/** The focus request the shown chat's composer should take, once; null for none. */
export function usePendingComposerFocus(): number | null {
  return useChatStore((state) =>
    state.panelOpen &&
    state.composerFocusRevision > state.composerFocusHandledRevision
      ? state.composerFocusRevision
      : null
  );
}
