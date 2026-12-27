import type { BackgroundOutputs } from "../../../background/types";
import type { WorktreeChange } from "../../../bindings";
import { MARKER_TEXT } from "../../thread/toolChange/worktreeDelta";

type ParsedPatch = BackgroundOutputs["patch"][number];

/** What the diff says of a file it has no lines to draw for; null when it has. */
export function noDiffText(
  file: WorktreeChange,
  parsed: ParsedPatch | undefined
): string | null {
  if (file.marker) return MARKER_TEXT[file.marker];
  if (!parsed?.files) return "Diff could not be displayed";
  if (parsed.files.length === 0)
    return "No text hunks (mode or metadata change).";
  return null;
}

/**
 * The files, each with its parsed patch, in the order the diff shows them:
 * those it only names are above those it draws.
 */
export function inDiffOrder(
  files: readonly WorktreeChange[],
  parsed: BackgroundOutputs["patch"]
): { files: WorktreeChange[]; parsed: ParsedPatch[] } {
  const pairs = files.map((file, index) => ({
    file,
    patch: parsed.at(index) ?? { files: null, reviewFiles: [] },
  }));
  const isNamed = ({ file, patch }: (typeof pairs)[number]) =>
    noDiffText(file, patch) !== null;
  const ordered = [
    ...pairs.filter(isNamed),
    ...pairs.filter((pair) => !isNamed(pair)),
  ];

  return {
    files: ordered.map(({ file }) => file),
    parsed: ordered.map(({ patch }) => patch),
  };
}
