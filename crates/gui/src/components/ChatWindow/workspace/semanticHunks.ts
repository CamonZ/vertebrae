import type {
  DeclarationDiff,
  Facts,
  LineSpan,
  Occurrence,
  ScopeSegment,
} from "../../../bindings";
import { factKey, orderFacts, type FactGroup } from "./semanticFacts";
import type { FilePatch, HunkRow } from "../../thread/toolChange/diffLineMapper";

export type DiffSide = "deletions" | "additions";

export interface Declared {
  keyword: string;
  name: string;
}

export type SemanticChip =
  | { kind: "added" | "removed"; declaration: Declared | null }
  | { kind: "changed" | "signature" | "formatting" }
  | { kind: "renamed"; from: string; to: string; sites: number; declaration: Declared | null }
  | { kind: "moved"; direction: "from" | "to"; line: number; side: DiffSide; declaration: Declared | null };

export interface DeclarationSummary {
  added: readonly Declared[];
  removed: readonly Declared[];
  renamed: readonly { keyword: string; from: string; to: string }[];
  moved: readonly Declared[];
}

export interface SemanticLabel {
  side: DiffSide;
  lineNumber: number;
  declarationIndices?: readonly number[];
  singleLine?: boolean;
  inScope?: boolean;
  scope: readonly ScopeSegment[];
  chips: readonly SemanticChip[];
  facts: readonly FactGroup[];
  test: boolean;
}

export function labelChips(label: SemanticLabel): readonly SemanticChip[] {
  return label.chips.filter((chip) => {
    if (chip.kind === "changed" || chip.kind === "formatting") return false;
    if (chip.kind === "added" || chip.kind === "removed")
      return chip.declaration !== null && !label.singleLine;
    return true;
  });
}

export interface SemanticHunks {
  labels: readonly SemanticLabel[];
  formattingOnly: boolean;
  summary: DeclarationSummary;
}

interface Located {
  chip: SemanticChip | null;
  old: LineSpan | null;
  new: LineSpan | null;
  sites: readonly Occurrence[];
  home: readonly ScopeSegment[];
  key: string;
  declarationIndex: number;
  facts: Facts;
  owner: Declared | null;
  header: ScopeSegment | null;
}

interface Block {
  hunk: number;
  rows: HunkRow[];
  oldLines: number[];
  newLines: number[];
  located: Located[];
}

const isMember = (subject: ScopeSegment | null) =>
  subject?.kind === "field" || subject?.kind === "variant";

const named = ({ keyword, name }: ScopeSegment): Declared => ({ keyword, name });

const movedChip = (declaration: Declared | null): SemanticChip => ({
  kind: "moved",
  direction: "from",
  line: 0,
  side: "deletions",
  declaration,
});

function locate(declarations: readonly DeclarationDiff[]): Located[] {
  return declarations.flatMap((declaration, index): Located[] => {
    const { scope, subject, change } = declaration;
    const inside = subject ? [...scope, subject] : scope;
    const self = subject && named(subject);
    const out: Located[] = [];
    const push = (
      home: readonly ScopeSegment[],
      key: string,
      facts: Facts,
      chip: SemanticChip | null,
      old: LineSpan | null,
      next: LineSpan | null,
      sites: readonly Occurrence[] = []
    ) =>
      out.push({ chip, old, new: next, sites, home, key, declarationIndex: index, facts, owner: self, header: subject });

    const wholeKey = String(index);
    if (change.kind === "added") push(scope, wholeKey, declaration.facts, null, null, change.new);
    else if (change.kind === "removed") push(scope, wholeKey, declaration.facts, null, change.old, null);
    else if (change.kind === "moved") push(scope, wholeKey, declaration.facts, movedChip(self), change.old, change.new);
    else if (change.kind === "renamed")
      push(scope, wholeKey, declaration.facts, { kind: "renamed", from: change.from, to: change.to, sites: change.sites.length, declaration: self }, change.old, change.new, change.sites);

    const partKey = `${wholeKey}/`;
    for (const part of declaration.parts) {
      if (part.kind === "added") push(inside, partKey, part.facts, { kind: "added", declaration: null }, null, part.new);
      else if (part.kind === "removed") push(inside, partKey, part.facts, { kind: "removed", declaration: null }, part.old, null);
      else if (part.kind === "changed" || part.kind === "signature") push(inside, partKey, part.facts, { kind: part.kind }, part.old, part.new);
      else if (part.kind === "moved") push(inside, partKey, part.facts, movedChip(null), part.old, part.new);
      else push(inside, partKey, part.facts, { kind: "renamed", from: part.from, to: part.to, sites: part.sites.length, declaration: null }, part.old, part.new, part.sites);
    }
    return out;
  });
}

const squash = (rows: readonly HunkRow[], kind: HunkRow["kind"]) =>
  rows.filter((r) => r.kind === kind).map((r) => r.text).join("").replace(/\s+/g, "");

function blocks(patch: FilePatch): Block[] {
  const out: Block[] = [];
  patch.hunks.forEach((hunk, index) => {
    let current: Block | null = null;
    for (const row of hunk.rows) {
      if (row.kind === "context") {
        current = null;
        continue;
      }
      if (!current) {
        current = { hunk: index, rows: [], oldLines: [], newLines: [], located: [] };
        out.push(current);
      }
      current.rows.push(row);
      if (row.kind === "del" && row.oldLine !== null) current.oldLines.push(row.oldLine);
      if (row.kind === "add" && row.newLine !== null) current.newLines.push(row.newLine);
    }
  });
  return out;
}

const within = (span: LineSpan | null, line: number) =>
  span !== null && span.start <= line && line <= span.end;

const touches = (block: Block, entry: Located) =>
  block.oldLines.some((line) => within(entry.old, line)) ||
  block.newLines.some((line) => within(entry.new, line)) ||
  entry.sites.some((s) => block.oldLines.includes(s.old_line) || block.newLines.includes(s.new_line));

const linesBefore = (start: number, count: number) => (count === 0 ? start : start - 1);

function addChips(target: SemanticChip[], chips: readonly SemanticChip[]) {
  for (const chip of chips)
    if (!target.some((existing) => chipText(existing) === chipText(chip))) target.push(chip);
}

function chipsFor(block: Block): SemanticChip[] {
  const chips: SemanticChip[] = [];
  for (const { chip } of block.located) if (chip && chip.kind !== "moved") addChips(chips, [chip]);
  if (chips.some((c) => c.kind === "added") && chips.some((c) => c.kind === "removed")) {
    const merged = chips.filter((c) => c.kind !== "added" && c.kind !== "removed");
    if (!merged.some((c) => c.kind === "changed")) merged.unshift({ kind: "changed" });
    chips.splice(0, chips.length, ...merged);
  }
  if (chips.some((c) => c.kind === "renamed" || c.kind === "signature"))
    return chips.filter(
      (c) => c.kind !== "changed" && !((c.kind === "added" || c.kind === "removed") && c.declaration === null)
    );
  return chips;
}

const labelPlace = (block: Block): { side: DiffSide; lineNumber: number } => {
  const firstNew = block.newLines.at(0);
  return firstNew !== undefined
    ? { side: "additions", lineNumber: firstNew }
    : { side: "deletions", lineNumber: block.oldLines.at(0) ?? 0 };
};

function joinedHunks(patch: FilePatch): Set<number> {
  const joined = new Set<number>();
  let previousEnd = 0;
  patch.hunks.forEach((hunk, index) => {
    const before = linesBefore(hunk.newStart, hunk.newCount);
    if (index > 0 && before - previousEnd <= 0) joined.add(index);
    previousEnd = before + hunk.newCount;
  });
  return joined;
}

const factsFor = (entry: Located): FactGroup => ({
  owner: entry.owner,
  whole: false,
  facts: entry.facts.items,
  omitted: entry.facts.omitted,
});

export function semanticHunks(
  patch: FilePatch,
  declarations: readonly DeclarationDiff[]
): SemanticHunks {
  const all = locate(declarations);
  const changed = blocks(patch);
  for (const block of changed) block.located = all.filter((entry) => touches(block, entry));
  const joined = joinedHunks(patch);

  const visible = { additions: new Set<number>(), deletions: new Set<number>() };
  for (const hunk of patch.hunks) {
    for (const row of hunk.rows) {
      if (row.oldLine !== null) visible.deletions.add(row.oldLine);
      if (row.newLine !== null) visible.additions.add(row.newLine);
    }
  }

  const headerAt = (header: ScopeSegment | null) => {
    if (header?.new_line != null && visible.additions.has(header.new_line))
      return { side: "additions" as const, lineNumber: header.new_line };
    if (header?.old_line != null && visible.deletions.has(header.old_line))
      return { side: "deletions" as const, lineNumber: header.old_line };
    return null;
  };

  type Placed = SemanticLabel & { chips: SemanticChip[]; facts: FactGroup[]; declarationIndices: number[] };
  const labels: Placed[] = [];
  const place = (
    { side, lineNumber }: { side: DiffSide; lineNumber: number },
    scope: readonly ScopeSegment[],
    chips: readonly SemanticChip[],
    groups: readonly FactGroup[],
    indices: readonly number[] = [],
    singleLine = false,
    inScope = false
  ) => {
    const existing = labels.find((l) => l.side === side && l.lineNumber === lineNumber);
    const label: Placed =
      existing ?? { side, lineNumber, scope, chips: [], facts: [], test: false, declarationIndices: [] };
    if (!existing) labels.push(label);
    if (inScope && scope.length > 0) label.inScope = true;
    if (singleLine && !existing) label.singleLine = true;
    else delete label.singleLine;
    addChips(label.chips, chips);
    addGroups(label.facts, groups);
    for (const index of indices)
      if (!label.declarationIndices.includes(index)) label.declarationIndices.push(index);
    return label;
  };

  const oldLines = changed.flatMap((b) => b.oldLines);
  const newLines = changed.flatMap((b) => b.newLines);
  for (const entry of all) {
    const { chip, old, new: next } = entry;
    if (chip?.kind !== "moved" || !old || !next) continue;
    const from = oldLines.find((l) => within(old, l));
    const to = newLines.find((l) => within(next, l));
    const placeMove = (side: DiffSide, lineNumber: number | undefined, direction: "from" | "to", targetLine: number, targetSide: DiffSide) => {
      if (lineNumber === undefined) return;
      place({ side, lineNumber }, entry.home, [{ ...chip, direction, line: targetLine, side: targetSide }], [factsFor(entry)], [entry.declarationIndex], false, chip.declaration === null);
    };
    placeMove("deletions", from, "to", to ?? next.start, "additions");
    placeMove("additions", to, "from", from ?? old.start, "deletions");
  }

  const recent = new Map<string, { hunk: number; label: Placed }>();
  for (const block of changed) {
    if (!block.located.length && squash(block.rows, "del") === squash(block.rows, "add"))
      place(labelPlace(block), [], [{ kind: "formatting" }], []);
    const groups = new Map<string, Located[]>();
    for (const entry of block.located) {
      if (!entry.chip || entry.chip.kind === "moved") continue;
      const group = groups.get(entry.key) ?? [];
      group.push(entry);
      groups.set(entry.key, group);
    }
    for (const [key, entries] of groups) {
      const entry = entries.at(0);
      if (!entry) continue;
      const header = headerAt(entry.header);
      const previous = recent.get(key);
      const together =
        previous && (previous.hunk === block.hunk || (previous.hunk === block.hunk - 1 && joined.has(block.hunk)));
      const touched: Block = {
        ...block,
        located: entries,
        oldLines: block.oldLines.filter((l) => entries.some(({ old, sites }) => within(old, l) || sites.some((s) => s.old_line === l))),
        newLines: block.newLines.filter((l) => entries.some(({ new: next, sites }) => within(next, l) || sites.some((s) => s.new_line === l))),
      };
      recent.set(key, {
        hunk: block.hunk,
        label: place(
          header ?? (together ? previous.label : labelPlace(touched)),
          entry.home,
          chipsFor(touched),
          entries.map(factsFor),
          [entry.declarationIndex],
          !together && touched.oldLines.length <= 1 && touched.newLines.length <= 1,
          !header
        ),
      });
    }
  }

  for (const [index, declaration] of declarations.entries()) {
    const { change, subject } = declaration;
    if ((change.kind !== "added" && change.kind !== "removed") || !subject) continue;
    const added = change.kind === "added";
    const span = added ? change.new : change.old;
    const lines = added ? newLines : oldLines;
    const side: DiffSide = added ? "additions" : "deletions";
    if (!lines.some((l) => within(span, l))) continue;
    const member = isMember(subject);
    const owner = member ? headerAt(declaration.scope.at(-1) ?? null) : null;
    const lineNumber = visible[side].has(change.head)
      ? change.head
      : lines.find((l) => l >= change.head && within(span, l));
    if (lineNumber === undefined) continue;
    place(
      owner ?? { side, lineNumber },
      declaration.scope,
      owner ? [] : [{ kind: change.kind, declaration: named(subject) }],
      [{ owner: named(subject), whole: true, facts: declaration.facts.items, omitted: declaration.facts.omitted }],
      [index],
      change.head === span.end,
      member && !owner
    );
  }

  labels.sort((a, b) => a.lineNumber - b.lineNumber || b.side.localeCompare(a.side));
  for (const label of labels) {
    label.test = label.facts.some((g) => g.facts.some((f) => f.kind.type === "test_code"));
    label.facts = label.facts
      .map((g) => ({ ...g, facts: orderFacts(g.facts.filter((f) => f.kind.type !== "test_code")) }))
      .filter((g) => g.facts.length > 0 || g.omitted > 0);
  }

  return {
    labels,
    formattingOnly: changed.length > 0 && declarations.length === 0,
    summary: declarationSummary(declarations),
  };
}

export function declarationSummary(declarations: readonly DeclarationDiff[]): DeclarationSummary {
  const summary = {
    added: [] as Declared[],
    removed: [] as Declared[],
    renamed: [] as { keyword: string; from: string; to: string }[],
    moved: [] as Declared[],
  };
  for (const { change, subject } of declarations) {
    if (!subject || change.kind === "modified") continue;
    if (change.kind === "renamed")
      summary.renamed.push({ keyword: subject.keyword, from: change.from, to: change.to });
    else summary[change.kind].push(named(subject));
  }
  return summary;
}

const label = (d: Declared) => `${d.keyword} ${d.name}`;

export const summaryCounts = (summary: DeclarationSummary): string =>
  (
    [
      [summary.added.length, "added"],
      [summary.removed.length, "removed"],
      [summary.renamed.length, "renamed"],
      [summary.moved.length, "moved"],
    ] as const
  )
    .filter(([count]) => count > 0)
    .map(([count, word]) => `${String(count)} ${word}`)
    .join(" · ");

export const summaryDetail = (summary: DeclarationSummary): string =>
  [
    ...summary.added.map((d) => `added ${label(d)}`),
    ...summary.removed.map((d) => `removed ${label(d)}`),
    ...summary.renamed.map((r) => `renamed ${r.keyword} ${r.from} → ${r.to}`),
    ...summary.moved.map((d) => `moved ${label(d)}`),
  ].join("\n");

export function chipText(chip: SemanticChip): string {
  switch (chip.kind) {
    case "added":
    case "removed":
      return chip.declaration ? `${chip.kind} ${label(chip.declaration)}` : chip.kind;
    case "changed":
      return "changed";
    case "signature":
      return "signature changed";
    case "formatting":
      return "formatting only";
    case "renamed":
      return chip.declaration
        ? `renamed ${chip.declaration.keyword} ${chip.from} → ${chip.to}`
        : `renamed ${chip.from} → ${chip.to}`;
    case "moved":
      return chip.declaration
        ? `moved ${label(chip.declaration)} ${chip.direction} L${String(chip.line)}`
        : `moved ${chip.direction} L${String(chip.line)}`;
  }
}

function addGroups(target: FactGroup[], groups: readonly FactGroup[]) {
  const same = (a: FactGroup["owner"], b: FactGroup["owner"]) =>
    a === b || (a !== null && b !== null && a.keyword === b.keyword && a.name === b.name);
  for (const group of groups) {
    const index = target.findIndex((e) => e.whole === group.whole && same(e.owner, group.owner));
    if (index < 0) {
      target.push({ ...group, facts: [...group.facts] });
      continue;
    }
    const existing = target.at(index);
    if (!existing) continue;
    const keys = new Set(existing.facts.map(factKey));
    target[index] = {
      ...existing,
      facts: [...existing.facts, ...group.facts.filter((f) => !keys.has(factKey(f)))],
      omitted: existing.omitted + group.omitted,
    };
  }
}
