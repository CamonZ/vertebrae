import { backgroundClient } from "../../../background/client";
import type {
  BackgroundOutputs,
  BackgroundTask,
} from "../../../background/types";
import type { WorktreeChange } from "../../../bindings";

/** Each file's patch parsed for the diff and the walk, off the main thread. */
export async function parseChanges(
  files: readonly WorktreeChange[],
  signal: AbortSignal
): Promise<BackgroundOutputs["patch"]> {
  const task: Extract<BackgroundTask, { kind: "patch" }> = {
    kind: "patch",
    patches: files.map((file) => (file.marker ? "" : file.patch)),
    review: true,
  };
  if (typeof Worker !== "undefined") return backgroundClient.run(task, signal);

  const { preparePatches } = await import(
    "../../thread/toolChange/preparePatches"
  );
  return preparePatches(task);
}
