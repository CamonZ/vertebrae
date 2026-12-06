import { useRetainedEventListener } from "./useRetainedEventListener";

import {
  removeArtifactFromQueryCache,
  invalidateArtifactQuery,
} from "../query";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";

/** Refreshes attachment projections after artifact or link CDC updates. */
export function useArtifactChangeListener() {
  useRetainedEventListener("artifactChangedEvent", (payload) => {
    const { scope } = payload;

    const presentationKey = queryKeys.artifacts.presentations(scope);

    void queryClient.invalidateQueries({ queryKey: presentationKey });
    void queryClient.invalidateQueries({
      queryKey: queryKeys.artifacts.inspector(scope, payload.artifact_id),
    });

    if (payload.change_type === "Deleted") {
      removeArtifactFromQueryCache(payload.artifact_id, payload.task_id, scope);
    } else {
      // Artifact CDC only has file fields, while the rendered list item
      // includes attachment-local logical name and metadata. Refetch the
      // projection instead of replacing a complete entry with raw CDC.
      invalidateArtifactQuery(payload.artifact_id, payload.task_id, scope);
    }
  });
}
