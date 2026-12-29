import { commands, events, type VertebraeModelSnapshot } from "../../../bindings";
import { useModelManager, type ModelSource } from "../useModelManager";

const source: ModelSource<VertebraeModelSnapshot> = {
  load: () => commands.getVertebraeModel(),
  listen: (heard) =>
    events.vertebraeModelSnapshot.listen(({ payload }) => { heard(payload); }),
};

/** The Vertebrae model section's state and its operations. */
export function useVertebraeModel() {
  const { run, ...state } = useModelManager(source);
  return {
    ...state,
    download: () => run(commands.downloadVertebraeModel),
    cancel: () => run(commands.cancelVertebraeModelDownload),
    remove: () => run(commands.deleteVertebraeModel),
    chooseFolder: (path: string | null) =>
      run(() => commands.setVertebraeModelPath(path)),
  };
}
