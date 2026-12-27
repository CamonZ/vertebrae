import {
  commands,
  type LineSpan,
  type WorktreeChange,
} from "../../../../bindings";
import type { BackgroundOutputs } from "../../../../background/types";
import {
  canonicalPath,
  type FilePatch,
} from "../../../thread/toolChange/diffLineMapper";
import { fnv1a64 } from "../../../../utils/fnv1a64";
import { newFileHunk, walkSteps, type WalkStep } from "./walkSteps";

/** A new file's patch, to cut into pieces; `key` changes with the patch. */
export interface NewFile {
  path: string;
  patch: string;
  key: string;
}

/** Each file's own parsed patch, in the files' order. */
export function filePatches(
  files: readonly WorktreeChange[],
  parsed: BackgroundOutputs["patch"]
): (FilePatch | undefined)[] {
  return parsed.map(
    (file, index) =>
      file.reviewFiles.find(
        (patch) => canonicalPath(patch) === files[index]?.path
      ) ?? file.reviewFiles[0]
  );
}

export function newFilesOf(
  files: readonly WorktreeChange[],
  patches: readonly (FilePatch | undefined)[]
): NewFile[] {
  return files.flatMap((file, index) =>
    !file.marker && newFileHunk(patches[index])
      ? [{ path: file.path, patch: file.patch, key: fnv1a64(file.patch) }]
      : []
  );
}

/** New files cut into pieces by the backend (at declarations). */
export async function cutNewFiles(
  files: readonly NewFile[]
): Promise<(LineSpan[] | null)[]> {
  const result = await commands.walkPieces(
    files.map(({ path, patch }) => ({ path, patch }))
  );
  if (result.status === "error") throw new Error(result.error.message);
  return result.data;
}

/**
 * A comparison's walk steps, cut in one go. Rejects when new files cannot
 * be cut: a file kept whole would be a different chunk, not the same one.
 */
export async function cutSteps(
  files: readonly WorktreeChange[],
  parsed: BackgroundOutputs["patch"]
): Promise<WalkStep[]> {
  const patches = filePatches(files, parsed);
  const newFiles = newFilesOf(files, patches);
  const cuts = newFiles.length > 0 ? await cutNewFiles(newFiles) : [];
  const pieces = new Map(
    newFiles.map(({ path }, index) => [path, cuts[index] ?? null])
  );

  return walkSteps(files, patches, (path) => pieces.get(path) ?? null);
}
