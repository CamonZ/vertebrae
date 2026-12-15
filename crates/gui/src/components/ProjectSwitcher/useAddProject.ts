import { useCallback, useRef, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { commands } from "../../bindings";
import { errorMessage } from "../../query/commandResult";
import { activateProject } from "./projectActivation";

export type AddProjectState =
  | { status: "idle" }
  | { status: "adding"; path: string }
  | { status: "error"; path: string | null; message: string };

export function useAddProject(onAdded: () => void) {
  const [state, setState] = useState<AddProjectState>({ status: "idle" });
  const busy = useRef(false);

  const add = useCallback(
    async (path: string) => {
      setState({ status: "adding", path });

      try {
        const initialized = await commands.initializeProject(path, null);
        if (initialized.status === "error") {
          setState({
            status: "error",
            path,
            message: initialized.error.message,
          });
          return;
        }

        const activation = await activateProject({
          slug: initialized.data.slug,
          path,
        });
        if (activation.status === "error") {
          setState({ status: "error", path, message: activation.message });
          return;
        }

        setState({ status: "idle" });
        onAdded();
      } catch (error) {
        setState({ status: "error", path, message: errorMessage(error) });
      }
    },
    [onAdded]
  );

  const run = useCallback(
    async (choosePath: () => Promise<string | null>) => {
      if (busy.current) return;
      busy.current = true;

      try {
        const path = await choosePath();
        if (path) await add(path);
      } catch (error) {
        setState({ status: "error", path: null, message: errorMessage(error) });
      } finally {
        busy.current = false;
      }
    },
    [add]
  );

  const pick = useCallback(
    () =>
      run(async () => {
        const selected = await open({
          directory: true,
          multiple: false,
          title: "Select Project Directory",
        });
        return typeof selected === "string" ? selected : null;
      }),
    [run]
  );

  const retry = useCallback(() => {
    if (state.status === "error" && state.path) {
      const { path } = state;
      void run(() => Promise.resolve(path));
    }
  }, [run, state]);

  return { state, pick, retry };
}
