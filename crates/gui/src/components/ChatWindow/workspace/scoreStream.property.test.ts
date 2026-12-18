import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, test } from "vitest";
import type { ComparisonScore, WorktreeChange } from "../../../bindings";
import { required } from "../../../test/required";
import { receiveScores, startScores, type ScoreJob, type ScoreStream } from "./scoreStream";

const PATHS = ["a.ts", "b.ts", "c.ts"] as const;
const KINDS = ["hunk", "block", "function", "file", "diff"] as const;
const unit = (path: string, kind: string, line: number) => `${path}|${kind}|${String(line)}`;
const score = (path: string, kind: (typeof KINDS)[number], line: number, tag: string): ComparisonScore =>
  ({ kind, hunk: kind === "hunk" ? `@@ ${String(line)} @@` : undefined, path, line, end_line: line + 2, signals: [], scores: { gguf_sha256: tag, heads: {}, ui_hidden_probes: [] } }) as ComparisonScore;
const jobOf = (scope: number, versions: Map<string, number>): ScoreJob => ({
  scope: `comparison-${String(scope)}`,
  files: [...versions].map(([path, v]): WorktreeChange => ({
    path, old_path: null, status: "modified", patch: `@@ -1 +1 @@\n-old\n+${path} v${String(v)}`,
    marker: null, totals: { additions: 1, deletions: 1, binary_files: 0 },
  })),
});
const shownOf = (stream: ScoreStream) =>
  stream.scores.map((s) => [unit(s.path, s.kind, s.line), s.scores.gguf_sha256] as const).sort(([a], [b]) => a.localeCompare(b));

test("a rescore keeps what it has not replaced, within one comparison only", () => {
  hegel.test((tc) => {
    let scope = 0, tags = 0;
    const versions = new Map<string, number>(PATHS.map((p) => [p, 0]));
    const shown = new Map<string, string>(), stale = new Set<string>();
    let stream = startScores(null, jobOf(scope, versions));
    for (let i = 0, ops = tc.draw(gs.integers({ minValue: 1, maxValue: 30 })); i < ops; i++) {
      const op = tc.draw(gs.sampledFrom(["arrive", "arrive", "edit", "rescore", "remove", "restore", "switch"] as const));
      const path = tc.draw(gs.sampledFrom(PATHS));
      if (op === "arrive") {
        const present = [...versions.keys()];
        if (!present.length) continue;
        const batch = Array.from({ length: tc.draw(gs.integers({ minValue: 1, maxValue: 4 })) }, () =>
          score(tc.draw(gs.sampledFrom(present)), tc.draw(gs.sampledFrom(KINDS)), tc.draw(gs.integers({ minValue: 1, maxValue: 3 })), `t${String(tags++)}`)
        );
        stream = receiveScores(stream, batch);
        for (const s of batch) if (stale.delete(s.path)) for (const k of shown.keys()) if (k.startsWith(`${s.path}|`)) shown.delete(k);
        for (const s of batch) shown.set(unit(s.path, s.kind, s.line), s.scores.gguf_sha256);
      } else if (op === "switch") {
        scope += 1; shown.clear(); stale.clear(); stream = startScores(stream, jobOf(scope, versions));
      } else {
        const prev = new Map(versions);
        if (op === "edit" && versions.has(path)) versions.set(path, (versions.get(path) ?? 0) + 1);
        if (op === "remove") versions.delete(path);
        if (op === "restore" && !versions.has(path)) versions.set(path, prev.size);
        stream = startScores(stream, jobOf(scope, versions));
        for (const k of shown.keys()) if (!versions.has(required(k.split("|")[0]))) shown.delete(k);
        for (const p of stale) if (!versions.has(p)) stale.delete(p);
        for (const [p, v] of versions) if (prev.get(p) !== v) stale.add(p);
      }
      expect(shownOf(stream)).toEqual([...shown].sort(([a], [b]) => a.localeCompare(b)));
    }
  }, { testCases: 300 });
});
