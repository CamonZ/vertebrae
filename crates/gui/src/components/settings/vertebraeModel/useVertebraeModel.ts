import { useCallback, useEffect, useState } from "react";
import {
  commands,
  events,
  type CommandError,
  type Result,
  type VertebraeModelSnapshot,
} from "../../../bindings";
import { errorMessage, unwrapCommand } from "../../../query/commandResult";

/**
 * The model section's state from the Tauri side, plus its operations. Every
 * change arrives as an event; operations only report whether they were
 * accepted. The initial load fills in only until the first event: a load
 * answered after an event may be older than it, and any newer state
 * arrives as an event of its own.
 */
export function useVertebraeModel() {
  const [snapshot, setSnapshot] = useState<VertebraeModelSnapshot | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let active = true;
    let heard = false;
    let unlisten: (() => void) | undefined;
    void events.vertebraeModelSnapshot
      .listen(({ payload }) => {
        if (!active) return;
        heard = true;
        setSnapshot(payload);
      })
      .then((stop) => {
        if (active) unlisten = stop;
        else stop();
      });
    unwrapCommand(commands.getVertebraeModel())
      .then((loaded) => {
        if (active && !heard) setSnapshot(loaded);
      })
      .catch((reason: unknown) => {
        if (active) setError(errorMessage(reason));
      });
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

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

  return {
    snapshot,
    error,
    busy,
    download: () => run(commands.downloadVertebraeModel),
    cancel: () => run(commands.cancelVertebraeModelDownload),
    remove: () => run(commands.deleteVertebraeModel),
    chooseFolder: (path: string | null) =>
      run(() => commands.setVertebraeModelPath(path)),
  };
}
