import { useEffect, useState } from "react";
import { commands, events, type ParakeetDetails, type ParakeetModelSnapshot } from "../../bindings";
import { useModelManager, type ModelSource } from "../../components/settings/useModelManager";
import { errorMessage, unwrapCommand } from "../../query/commandResult";

const source: ModelSource<ParakeetModelSnapshot> = {
  load: () => commands.getParakeetModel(),
  listen: (heard) =>
    events.parakeetModelSnapshot.listen(({ payload }) => { heard(payload); }),
};

function useParakeetDetails() {
  const [details, setDetails] = useState<ParakeetDetails | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    unwrapCommand(commands.getParakeetDetails())
      .then((loaded) => { if (active) setDetails(loaded); })
      .catch((reason: unknown) => { if (active) setError(errorMessage(reason)); });
    return () => { active = false; };
  }, []);

  return { details, error };
}

/** What is offered, the model's state, and the operations on it. */
export function useParakeetModel() {
  const { details, error: detailsError } = useParakeetDetails();
  const { snapshot, error, busy, run } = useModelManager(source);

  /** Download under the terms on screen, first saving a new agreement. */
  const download = ({ terms }: ParakeetDetails, agreed: boolean) =>
    run(async () => {
      if (agreed) {
        const saved = await commands.acceptParakeetLicense(terms);
        if (saved.status === "error") return saved;
      }
      return commands.downloadParakeetModel(terms);
    });

  return {
    details,
    snapshot,
    error: error ?? detailsError,
    busy,
    download,
    cancel: () => run(() => commands.cancelParakeetModelDownload()),
  };
}
