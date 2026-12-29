import { useCallback, useEffect, useState } from "react";
import type { CommandError, Result } from "../../bindings";
import { errorMessage, unwrapCommand } from "../../query/commandResult";

/** Where a natively managed model's state comes from. Keep it stable. */
export interface ModelSource<Snapshot> {
  load: () => Promise<Result<Snapshot, CommandError>>;
  listen: (heard: (snapshot: Snapshot) => void) => Promise<() => void>;
}

/**
 * A model's state from the Tauri side, plus a runner for its operations.
 * Every change arrives as an event; operations only report whether they were
 * accepted. The initial load fills in only until the first event: a load
 * answered after an event may be older than it, and any newer state
 * arrives as an event of its own.
 */
export function useModelManager<Snapshot>(source: ModelSource<Snapshot>) {
  const [snapshot, setSnapshot] = useState<Snapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    // Read through functions: cleanup and events change these while the
    // load is in flight.
    const seen = { active: true, heard: false };
    const active = () => seen.active;
    const waiting = () => seen.active && !seen.heard;
    let unlisten: (() => void) | undefined;
    const fail = (reason: unknown) => {
      if (active()) setError(errorMessage(reason));
    };
    source
      .listen((next) => {
        if (!active()) return;
        seen.heard = true;
        setSnapshot(next);
      })
      .then((stop) => {
        if (active()) unlisten = stop;
        else stop();
      })
      .catch(fail);
    unwrapCommand(source.load())
      .then((loaded) => {
        if (waiting()) setSnapshot(loaded);
      })
      .catch(fail);
    return () => {
      seen.active = false;
      unlisten?.();
    };
  }, [source]);

  const run = useCallback(
    async (operation: () => Promise<Result<null, CommandError>>) => {
      setBusy(true);
      setError(null);
      try {
        await unwrapCommand(operation());
        return true;
      } catch (reason) {
        setError(errorMessage(reason));
        return false;
      } finally {
        setBusy(false);
      }
    },
    []
  );

  return { snapshot, error, busy, run };
}
