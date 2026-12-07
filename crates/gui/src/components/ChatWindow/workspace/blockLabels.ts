import type { ComparisonScore, Signal } from "../../../bindings";
import { fileRows, type FileContext } from "../../thread/toolChange/diffGaps";
import type { FilePatch } from "../../thread/toolChange/diffLineMapper";
import { descriptors } from "./signals/probeCatalog";

const percent = (p: number) => Math.round(p * 100) + "%";

type ScopeScore = ComparisonScore & { kind: ScopeSignals["scope"] };
const isScope = (score: ComparisonScore): score is ScopeScore =>
  score.kind === "block" || score.kind === "function";

/**
 * Scored code blocks and functions of each file, placed on the first line the
 * diff shows of each: quiet orientation labels for blocks, and the review
 * signals each block or function fires, once at its own scope.
 */
export function scoredScopes(
  scores: readonly ComparisonScore[],
  patches: ReadonlyMap<string, FilePatch>,
  context: (path: string) => FileContext | undefined
) {
  const result = new Map<
    string,
    { labels: BlockLabel[]; signals: ScopeSignals[] }
  >();
  const byPath = new Map<string, ScopeScore[]>();
  for (const score of scores) {
    if (!isScope(score)) continue;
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
    const anchorOf = (score: ScopeScore) => {
      const anchor = lines.find((line) => line >= score.line);
      return anchor !== undefined && anchor <= score.end_line
        ? anchor
        : undefined;
    };
    const labels: BlockLabel[] = [];
    const signals: ScopeSignals[] = [];
    // Functions first: a function's row precedes its first block's row.
    const ordered = [...entries].sort(
      (a, b) =>
        a.line - b.line ||
        Number(a.kind === "block") - Number(b.kind === "block")
    );
    for (const score of ordered) {
      const anchor = anchorOf(score);
      if (anchor === undefined) continue;
      const span = { anchor, start: score.line, end: score.end_line };
      if (score.signals.length)
        signals.push({ ...span, scope: score.kind, signals: score.signals });
      if (score.kind !== "block") continue;
      const [form] = descriptors(score.scores, "block_form");
      if (!form) continue;
      const [subject] = descriptors(score.scores, "block_subject");
      const showSubject =
        subject && subject.id !== "none" && subject.probability >= 0.35;
      labels.push({
        ...span,
        title: [
          form.label + (form.probability < 0.5 ? " (guess)" : ""),
          showSubject && subject.label,
        ]
          .filter(Boolean)
          .join(" · "),
        detail: [
          `Lines ${score.line}–${score.end_line}`,
          `Form ${percent(form.probability)}`,
          subject && `Subject ${percent(subject.probability)}`,
        ]
          .filter(Boolean)
          .join(" · "),
      });
    }
    result.set(path, { labels, signals });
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

/** The signals one block or function fires, under the first line shown. */
export interface ScopeSignals {
  scope: "block" | "function";
  anchor: number;
  start: number;
  end: number;
  signals: Signal[];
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
