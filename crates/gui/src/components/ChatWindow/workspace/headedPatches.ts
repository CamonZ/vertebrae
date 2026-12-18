import {
  canonicalPath,
  type FilePatch,
} from "../../thread/toolChange/diffLineMapper";
import type { BackgroundOutputs } from "../../../background/types";
import { preparePatches } from "../../thread/toolChange/preparePatches";
import { functionHeadLines, withFunctionHeads } from "./functionHeads";
import type { ChangeFile } from "./useChangeFiles";

type ParsedPatch = BackgroundOutputs["patch"][number];

export function patchesByPathOf(patches: readonly ParsedPatch[]) {
  const byPath = new Map<string, FilePatch>();
  for (const result of patches)
    for (const file of result.reviewFiles)
      byPath.set(canonicalPath(file), file);
  return byPath;
}

/** A file's parsed patch and the one shown for it once the file is loaded. */
export interface HeadedPatch {
  source: ParsedPatch;
  shown: ParsedPatch;
}

/**
 * `source` with the opening line of each changed function added as context
 * (see `functionHeads.ts`); `source` itself when there is none to add.
 */
export function withHeads(
  patch: string,
  source: ParsedPatch,
  loaded: ChangeFile
): ParsedPatch {
  const { contents, semantic } = loaded;
  if (
    !contents ||
    semantic?.status !== "semantic" ||
    source.files?.length !== 1 ||
    source.reviewFiles.length !== 1 ||
    !source.reviewFiles[0]
  )
    return source;
  const text = withFunctionHeads(
    patch,
    source.reviewFiles[0],
    contents.newFile.contents.split("\n"),
    functionHeadLines(semantic.view)
  );
  if (text === null) return source;
  return parseHeadedPatch(text, source);
}

function parseHeadedPatch(text: string, source: ParsedPatch): ParsedPatch {
  const shown = preparePatches({
    kind: "patch",
    patches: [text],
    review: true,
  }).at(0);
  return shown?.files?.length === 1 && shown.reviewFiles.length === 1
    ? shown
    : source;
}
