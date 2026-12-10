import type {
  Probe,
  ProbeCatalog,
  ProbeScope,
  Review,
  Scores,
  Signal,
} from "../../../../bindings";
import { PROBE_CATALOG } from "../../../../probeCatalog.generated";

/** `T` as a deeply readonly value, the shape of a generated constant. */
type Frozen<T> = T extends (infer U)[]
  ? readonly Frozen<U>[]
  : T extends object
    ? { readonly [K in keyof T]: Frozen<T[K]> }
    : T;

/** The generated constant, checked against the Rust catalog type. */
export const CATALOG: Frozen<ProbeCatalog> = PROBE_CATALOG;

export type CatalogProbe = Frozen<Probe>;

export interface CatalogEntry {
  head: string;
  scope: ProbeScope;
  probe: CatalogProbe;
}

export type ReviewEntry = CatalogEntry & {
  probe: CatalogProbe & { review: Frozen<Review> };
};

const entries = new Map(
  CATALOG.heads.flatMap((head) =>
    head.probes.map(
      (probe) =>
        [
          head.name + "/" + probe.id,
          { head: head.name, scope: head.scope, probe },
        ] as const
    )
  )
);

export function catalogEntry(
  head: string,
  probe: string
): CatalogEntry | undefined {
  return entries.get(head + "/" + probe);
}

/** A review signal's catalog entry; undefined for descriptors. */
export function reviewEntry(
  head: string,
  probe: string
): ReviewEntry | undefined {
  const entry = catalogEntry(head, probe);
  return entry?.probe.review ? (entry as ReviewEntry) : undefined;
}

export interface Finding {
  signal: Signal;
  entry: ReviewEntry;
}

export function findings(signals: readonly Signal[]): Finding[] {
  return signals.flatMap((signal) => {
    const entry = reviewEntry(signal.head, signal.probe);

    return entry ? [{ signal, entry }] : [];
  });
}

export function firesAny(signals: readonly Signal[]): boolean {
  return signals.some((signal) => reviewEntry(signal.head, signal.probe));
}

export interface Descriptor {
  id: string;
  label: string;
  meaning: string;
  probability: number;
}

/** A ranked head's descriptors, most likely first, in catalog wording. */
export function descriptors(
  scores: Scores | undefined,
  head: string
): Descriptor[] {
  return Object.entries(scores?.heads[head] ?? {})
    .flatMap(([id, probability]) => {
      const probe = catalogEntry(head, id)?.probe;
      return probe && probability !== undefined
        ? [{ id, label: probe.label, meaning: probe.meaning, probability }]
        : [];
    })
    .sort((a, b) => b.probability - a.probability);
}

export const SCOPE_NAMES: Record<ProbeScope, string> = {
  block: "block",
  hunk: "hunk",
  diff: "file's change",
  file: "file",
  function: "function",
  test_pair: "code and its tests",
};
