import type { NavigateFunction } from "react-router-dom";

/** Under Settings, so the rail marks Settings while it is open. */
export const PARAKEET_PATH = "/settings/parakeet";

/**
 * Open the speech model's download page: from Settings, the command palette,
 * or the first use of dictation. An open chat stays beside it, draft and all.
 */
export function openParakeetPage(navigate: NavigateFunction) {
  void navigate(PARAKEET_PATH);
}
