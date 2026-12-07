/**
 * The opening line of the function a change sits in, shown as context above
 * it. A diff reveals collapsed lines only from a gap's edges, so the line is
 * added to the patch as a hunk of its own: the lines above it and between it
 * and the change stay collapsed, each still revealable.
 *
 * No React or Pierre runtime imports.
 */
import type { FilePatch } from "../../thread/toolChange/diffLineMapper";
import type { SemanticHunks } from "./semanticHunks";

/** Lines that precede a hunk on one side (`@@ -5,0` sits after line 5). */
const linesBefore = (start: number, count: number) =>
  count === 0 ? start : start - 1;

/** New-file opening lines of the innermost function around each change. */
export function functionHeadLines(view: SemanticHunks): number[] {
  const heads = new Set<number>();
  for (const label of view.labels) {
    const line = label.scope
      .filter(({ kind }) => kind === "function" || kind === "method")
      .at(-1)?.new_line;
    if (line != null) heads.add(line);
  }
  return [...heads].sort((a, b) => a - b);
}

/**
 * `patch` (one file's, parsed as `file`) with the nearest of `heads` above
 * each hunk added as context, where that line is collapsed. A head right
 * above a hunk joins it. Null when there is nothing to add.
 */
export function withFunctionHeads(
  patch: string,
  file: FilePatch,
  newLines: readonly string[],
  heads: readonly number[]
): string | null {
  const lines = patch.split("\n");
  const headers = lines.flatMap((line, index) =>
    line.startsWith("@@ ") ? [index] : []
  );
  if (heads.length === 0 || headers.length !== file.hunks.length) return null;

  const ends = file.hunks.map(
    (hunk) => linesBefore(hunk.newStart, hunk.newCount) + hunk.newCount
  );
  let added = false;
  // Last hunk first, so the header indices above stay valid.
  for (let index = file.hunks.length - 1; index >= 0; index--) {
    const hunk = file.hunks[index];
    const above = linesBefore(hunk.newStart, hunk.newCount);
    const gapStart = index === 0 ? 1 : ends[index - 1] + 1;
    const head = heads
      .filter((line) => line >= gapStart && line <= above)
      .at(-1);
    const text = head === undefined ? undefined : newLines[head - 1];
    if (head === undefined || text === undefined) continue;
    const old = linesBefore(hunk.oldStart, hunk.oldCount) - (above - head);
    const row = ` ${text.replace(/\r?\n$/, "")}`;
    if (head === above) {
      const section = lines[headers[index]].replace(/^@@ [^@]* @@/, "");
      lines.splice(
        headers[index],
        1,
        `@@ -${old},${hunk.oldCount + 1} +${head},${hunk.newCount + 1} @@${section}`,
        row
      );
    } else {
      lines.splice(headers[index], 0, `@@ -${old},1 +${head},1 @@`, row);
    }
    added = true;
  }
  return added ? lines.join("\n") : null;
}
