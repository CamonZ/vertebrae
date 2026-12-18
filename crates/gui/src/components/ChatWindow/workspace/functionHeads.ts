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

function spliceHeadLine(
  lines: string[],
  headerIndex: number,
  hunk: FilePatch["hunks"][number],
  head: number,
  above: number,
  text: string
): void {
  const old = linesBefore(hunk.oldStart, hunk.oldCount) - (above - head);
  const row = ` ${text.replace(/\r?\n$/, "")}`;
  if (head === above) {
    const section = (lines.at(headerIndex) ?? "").replace(/^@@ [^@]* @@/, "");
    lines.splice(
      headerIndex,
      1,
      `@@ -${String(old)},${String(hunk.oldCount + 1)} +${String(head)},${String(hunk.newCount + 1)} @@${section}`,
      row
    );
  } else {
    lines.splice(headerIndex, 0, `@@ -${String(old)},1 +${String(head)},1 @@`, row);
  }
}

function headAboveHunk(
  hunk: FilePatch["hunks"][number],
  prevEnd: number,
  heads: readonly number[],
  newLines: readonly string[]
): { head: number; above: number; text: string } | null {
  const above = linesBefore(hunk.newStart, hunk.newCount);
  const head = heads.filter((line) => line >= prevEnd + 1 && line <= above).at(-1);
  if (head === undefined) return null;
  const text = newLines.at(head - 1);
  return text === undefined ? null : { head, above, text };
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
    const hunk = file.hunks.at(index);
    const headerIndex = headers.at(index);
    const prevEnd = index === 0 ? 0 : (ends.at(index - 1) ?? 0);
    if (!hunk || headerIndex === undefined) continue;
    const match = headAboveHunk(hunk, prevEnd, heads, newLines);
    if (!match) continue;
    spliceHeadLine(lines, headerIndex, hunk, match.head, match.above, match.text);
    added = true;
  }
  return added ? lines.join("\n") : null;
}
