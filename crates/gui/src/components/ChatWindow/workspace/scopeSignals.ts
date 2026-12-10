import type { ComparisonScore, Signal } from "../../../bindings";
import { fileRows, type FileContext } from "../../thread/toolChange/diffGaps";
import type { FilePatch } from "../../thread/toolChange/diffLineMapper";
import { firesAny } from "./signals/probeCatalog";
import type { CodeEntity } from "../codeEntity";

type ScopeScore = ComparisonScore & { kind: ScopeSignals["scope"] };
const isScope = (score: ComparisonScore): score is ScopeScore =>
  score.kind === "block" || score.kind === "function";

/**
 * The review signals each scored block and function of each file fires, once
 * at its own scope, placed on the first line the diff shows of it. Orientation
 * descriptors (form, subject) stay out of the line diff: amid the code they
 * read as noise.
 */
export function scoredScopes(
  scores: readonly ComparisonScore[],
  patches: ReadonlyMap<string, FilePatch>,
  context: (path: string) => FileContext | undefined,
  /** The name of the function declared in these new lines of a file, if known. */
  nameOf?: (path: string, start: number, end: number) => string | undefined
) {
  const result = new Map<string, ScopeSignals[]>();
  const byPath = new Map<string, ScopeScore[]>();
  for (const score of scores) {
    if (!isScope(score) || !firesAny(score.signals)) continue;
    const entries = byPath.get(score.path) ?? [];
    entries.push(score);
    byPath.set(score.path, entries);
  }
  for (const [path, entries] of byPath) {
    const patch = patches.get(path);
    if (!patch) continue;
    // Visible new lines, in order.
    const lines = fileRows(patch, context(path)).flatMap((row) =>
      row.kind === "line" && row.row.newLine !== null ? [row.row.newLine] : []
    );
    // Functions first: a function's row precedes its first block's row.
    const ordered = [...entries].sort(
      (a, b) =>
        a.line - b.line ||
        Number(a.kind === "block") - Number(b.kind === "block")
    );
    const signals: ScopeSignals[] = [];
    for (const score of ordered) {
      const anchor = lines.find((line) => line >= score.line);
      if (anchor === undefined || anchor > score.end_line) continue;
      signals.push({
        path,
        anchor,
        start: score.line,
        end: score.end_line,
        scope: score.kind,
        name:
          score.kind === "function"
            ? nameOf?.(path, score.line, score.end_line)
            : undefined,
        signals: score.signals,
      });
    }
    if (signals.length) result.set(path, signals);
  }
  return result;
}

/** The signals one block or function fires, under the first line shown. */
export interface ScopeSignals {
  scope: "block" | "function";
  path: string;
  /** A function's name, where the file's declarations are known. */
  name?: string;
  anchor: number;
  start: number;
  end: number;
  signals: Signal[];
}

export function scopeEntity({
  scope,
  path,
  name,
  start,
  end,
}: ScopeSignals): CodeEntity {
  return scope === "function"
    ? { kind: "function", path, name: name ?? null, start, end }
    : { kind: "block", path, start, end };
}
