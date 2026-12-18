import { useCallback, useMemo } from "react";
import type { SemanticHunks } from "./semanticHunks";
import type { ChangeFiles, SemanticFile } from "./useChangeFiles";

export interface SemanticMode {
  on: boolean;
  /** The file's semantic view or line-diff reason; null while loading or off. */
  fileFor: (path: string) => SemanticFile | null;
  viewFor: (path: string) => SemanticHunks | undefined;
  /** `off`, `pending` until the file's result (and its labels) arrive, or `ready`. */
  status: (path: string) => "off" | "pending" | "ready";
}

/** Semantic mode's view of the loaded files in Changes. */
export function useSemanticMode(files: ChangeFiles, on: boolean): SemanticMode {
  const { fileFor: loadedFor } = files;
  const fileFor = useCallback(
    (path: string) => (on ? (loadedFor(path)?.semantic ?? null) : null),
    [on, loadedFor]
  );
  const viewFor = useCallback(
    (path: string) => {
      const file = fileFor(path);
      return file?.status === "semantic" ? file.view : undefined;
    },
    [fileFor]
  );
  const status = useCallback(
    (path: string) => (!on ? "off" : fileFor(path) ? "ready" : "pending"),
    [on, fileFor]
  );
  return useMemo(
    () => ({ on, fileFor, viewFor, status }),
    [on, fileFor, viewFor, status]
  );
}
