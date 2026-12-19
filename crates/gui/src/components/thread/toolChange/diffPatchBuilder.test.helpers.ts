type Op = { tag: "eq" | "del" | "add"; text: string };

function lcsTable(a: readonly string[], b: readonly string[]): number[][] {
  const table: number[][] = Array.from({ length: a.length + 1 }, () => new Array<number>(b.length + 1).fill(0));
  const cell = (r: number, c: number) => table.at(r)?.at(c) ?? 0;
  for (let i = a.length - 1; i >= 0; i--) {
    const row = table.at(i);
    if (!row) continue;
    for (let j = b.length - 1; j >= 0; j--) {
      row[j] = a.at(i) === b.at(j) ? cell(i + 1, j + 1) + 1 : Math.max(cell(i + 1, j), cell(i, j + 1));
    }
  }
  return table;
}

export function diffOps(a: readonly string[], b: readonly string[]): Op[] {
  const table = lcsTable(a, b);
  const cell = (r: number, c: number) => table.at(r)?.at(c) ?? 0;
  const ops: Op[] = [];
  let i = 0;
  let j = 0;
  while (i < a.length && j < b.length) {
    const ai = a.at(i) ?? "";
    const bj = b.at(j) ?? "";
    if (ai === bj) { ops.push({ tag: "eq", text: ai }); i++; j++; }
    else if (cell(i + 1, j) >= cell(i, j + 1)) { ops.push({ tag: "del", text: ai }); i++; }
    else { ops.push({ tag: "add", text: bj }); j++; }
  }
  ops.push(...a.slice(i).map((text): Op => ({ tag: "del", text })));
  ops.push(...b.slice(j).map((text): Op => ({ tag: "add", text })));
  return ops;
}

const range = (start0: number, count: number): string => {
  const start = count === 0 ? start0 : start0 + 1;
  return count === 1 ? String(start) : `${String(start)},${String(count)}`;
};

function hunkRanges(ops: readonly Op[], context: number): [number, number][] {
  const groups: [number, number][] = [];
  ops.forEach((op, idx) => {
    if (op.tag === "eq") return;
    const from = Math.max(0, idx - context);
    const to = Math.min(ops.length - 1, idx + context);
    const last = groups.at(-1);
    if (last && from <= last[1] + 1) last[1] = Math.max(last[1], to);
    else groups.push([from, to]);
  });
  return groups;
}

const OP_SIGN: Record<Op["tag"], string> = { eq: " ", del: "-", add: "+" };

export function hunksFor(a: readonly string[], b: readonly string[], context = 3): string {
  const ops = diffOps(a, b);
  const groups = hunkRanges(ops, context);
  if (groups.length === 0) return "";
  const before: [number, number][] = [];
  let o = 0;
  let nw = 0;
  for (const op of ops) {
    before.push([o, nw]);
    if (op.tag !== "add") o++;
    if (op.tag !== "del") nw++;
  }
  const out: string[] = [];
  for (const [from, to] of groups) {
    const slice = ops.slice(from, to + 1);
    const [bo, bn] = before.at(from) ?? [0, 0];
    const oldCount = slice.filter((op) => op.tag !== "add").length;
    const newCount = slice.filter((op) => op.tag !== "del").length;
    out.push(`@@ -${range(bo, oldCount)} +${range(bn, newCount)} @@`);
    for (const op of slice) out.push(`${OP_SIGN[op.tag]}${op.text}`);
  }
  return out.join("\n");
}

export function filePatch(options: {
  oldPath?: string;
  path: string;
  before: readonly string[] | null;
  after: readonly string[] | null;
  context?: number;
}): string {
  const { path, before, after, context } = options;
  const oldPath = options.oldPath ?? path;
  const lines = [`diff --git a/${oldPath} b/${path}`];
  if (before === null) lines.push("new file mode 100644");
  else if (after === null) lines.push("deleted file mode 100644");
  else if (oldPath !== path) lines.push("similarity index 100%", `rename from ${oldPath}`, `rename to ${path}`);
  const body = hunksFor(before ?? [], after ?? [], context);
  if (body) lines.push(`--- ${before === null ? "/dev/null" : `a/${oldPath}`}`, `+++ ${after === null ? "/dev/null" : `b/${path}`}`, body);
  return `${lines.join("\n")}\n`;
}

export function numbered(prefix: string, count: number): string[] {
  return Array.from({ length: count }, (_, i) => `${prefix}${String(i + 1)}`);
}
