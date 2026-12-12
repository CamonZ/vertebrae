import { useEffect, useRef } from "react";
import { useRetainedEventListener } from "./useRetainedEventListener";
import {
  applyArtifactChanges,
  createArtifactChangeBatcher,
  type ArtifactChangeBatcher,
} from "../query/artifactChanges";
import { useConnectionGeneration } from "../stores/projectSelection";

export function useArtifactChangeListener() {
  const connection = useConnectionGeneration();
  const batcherRef = useRef<ArtifactChangeBatcher | null>(null);

  useEffect(() => {
    const batcher = createArtifactChangeBatcher(applyArtifactChanges);
    batcherRef.current = batcher;

    return () => {
      batcher.dispose();
      if (batcherRef.current === batcher) {
        batcherRef.current = null;
      }
    };
  }, [connection]);

  useRetainedEventListener("artifactChangedEvent", (payload) => {
    batcherRef.current?.push(payload);
  });
}
