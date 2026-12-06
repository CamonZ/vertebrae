import { rankedPredictions, visibleSignals } from "./comparisonScores";
import type { ComparisonScore } from "../../../bindings";
import { fileRows, type FileContext } from "../../thread/toolChange/diffGaps";
import type { FilePatch } from "../../thread/toolChange/diffLineMapper";

const nameOf = (label: string) => label.replace(/_/g, " ");
const percent = (p: number) => Math.round(p * 100) + "%";

export function blockLabels(
  scores: readonly ComparisonScore[],
  patches: ReadonlyMap<string, FilePatch>,
  context: (path: string) => FileContext | undefined
) {
  const result = new Map<string, BlockLabel[]>();
  const byPath = new Map<string, ComparisonScore[]>();
  for (const score of scores) {
    if (score.kind !== "block" && score.kind !== "function") continue;
    const entries = byPath.get(score.path) ?? [];
    entries.push(score);
    byPath.set(score.path, entries);
  }
  for (const [path, entries] of byPath) {
    const patch = patches.get(path);
    if (!patch) continue;
    const lines = fileRows(patch, context(path)).flatMap((row) =>
      row.kind === "line" && row.row.newLine !== null ? [row.row.newLine] : []
    );
    const functions = entries.filter((score) => score.kind === "function");
    const blocks = entries
      .filter((score) => score.kind === "block")
      .sort((a, b) => a.line - b.line);
    const labels: BlockLabel[] = [];
    let cursor = 0;
    for (const block of blocks) {
      // Both the non-overlapping source blocks and visible lines are ordered.
      while (cursor < lines.length && lines[cursor] < block.line) cursor++;
      const anchor = lines[cursor];
      if (anchor === undefined || anchor > block.end_line) continue;
      const heads = block.scores.heads;
      const form = rankedPredictions(heads.block_form)[0];
      if (!form) continue;
      const subject = rankedPredictions(heads.block_subject)[0];
      const showSubject =
        subject && subject[0] !== "none" && subject[1] >= 0.35;
      const signals = new Set<string>();
      for (const fn of functions) {
        if (fn.line > block.end_line || fn.end_line < block.line) continue;
        for (const name of visibleSignals(fn.scores, "aposd_fn"))
          signals.add(name);
      }
      const flags = rankedPredictions(heads.block_flags).filter(
        ([, p]) => p >= 0.5
      );
      labels.push({
        anchor,
        start: block.line,
        end: block.end_line,
        title: [
          nameOf(form[0]) + (form[1] < 0.5 ? " (guess)" : ""),
          showSubject && nameOf(subject[0]),
        ]
          .filter(Boolean)
          .join(" · "),
        detail: [
          `Lines ${block.line}–${block.end_line}`,
          `Form ${percent(form[1])}`,
          subject && `Subject ${percent(subject[1])}`,
          flags.length && "Flags: " + flags.map(([n]) => nameOf(n)).join(", "),
          signals.size &&
            "APOSD: " +
              [...signals]
                .map((n) => nameOf(n.replace(/^s\d+_\d+_fn_/, "")))
                .join(", "),
        ]
          .filter(Boolean)
          .join(" · "),
      });
    }
    result.set(path, labels);
  }
  return result;
}

interface BlockLabel {
  anchor: number;
  start: number;
  end: number;
  title: string;
  detail: string;
}

export function hasBlockLabel(
  labels: readonly BlockLabel[] | undefined,
  label: { side: string; lineNumber: number }
) {
  return (
    label.side === "additions" &&
    labels?.some(
      (block) =>
        label.lineNumber >= block.start && label.lineNumber <= block.end
    )
  );
}

// Reconcile native disclosures with Pierre's recycled code rows. Keep existing
// nodes so arriving function scores preserve disclosure state and focus.
export function paintBlockLabels(
  root: ShadowRoot,
  diff: {
    getLineIndex(
      line: number,
      side: "additions"
    ): readonly number[] | undefined;
  },
  labels: readonly BlockLabel[]
) {
  const stale = new Set(
    root.querySelectorAll<HTMLElement>("[data-scored-block]")
  );
  for (const label of labels) {
    const index = diff.getLineIndex(label.anchor, "additions")?.join(",");
    if (index === undefined) continue;
    const row = root.querySelector(
      `[data-code]:is([data-additions],[data-unified]) [data-content] [data-line-index="${index}"]`
    );
    if (!row) continue;
    const key = label.start + "-" + label.end;
    let host = row.querySelector<HTMLElement>(`[data-scored-block="${key}"]`);
    if (!host) {
      host = root.ownerDocument.createElement("div");
      host.dataset.scoredBlock = key;
      // Keep UI text outside the source line's text and selection offsets.
      const shadow = host.attachShadow({ mode: "open" });
      const details = root.ownerDocument.createElement("details");
      details.append(
        root.ownerDocument.createElement("summary"),
        root.ownerDocument.createElement("span")
      );
      for (const event of ["pointerdown", "mousedown", "click"]) {
        details.addEventListener(event, (e) => e.stopPropagation());
      }
      details.addEventListener("keydown", (event) => {
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          event.stopPropagation();
          if (!event.repeat) details.open = !details.open;
        } else if (event.key === "Escape" && details.open) {
          event.stopPropagation();
          details.open = false;
        }
      });
      shadow.append(details);
      row.prepend(host);
    }
    stale.delete(host);
    const summary = host.shadowRoot?.querySelector("summary");
    const body = host.shadowRoot?.querySelector("span");
    if (summary && summary.textContent !== label.title)
      summary.textContent = label.title;
    if (body && body.textContent !== label.detail)
      body.textContent = label.detail;
  }
  for (const host of stale) host.remove();
}
