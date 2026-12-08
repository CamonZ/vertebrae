import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, test } from "vitest";
import type { ComparisonScore, WorktreeChange } from "../../../bindings";
import {
  receiveScores,
  startScores,
  type ScoreJob,
  type ScoreStream,
} from "./scoreStream";

/*
 * A comparison rescored while its files change, against a model of what a
 * reader should see: per unit, the latest score received for it.
 *
 * - switching comparison shows nothing until the new comparison's scores
 *   arrive;
 * - a rescore keeps every score of a file whose patch is unchanged;
 * - a file whose patch changed keeps its old scores until the rescore sends
 *   its first score for that file, which replaces them all;
 * - a file the comparison no longer has shows no scores;
 * - each unit shows once, with the score that arrived for it last.
 */

const PATHS = ["a.ts", "b.ts", "c.ts"] as const;
const KINDS = ["hunk", "block", "function", "file", "diff"] as const;

interface Model {
  scope: number;
  versions: Map<string, number>;
  shown: Map<string, string>;
  stale: Set<string>;
}

const unit = (path: string, kind: string, line: number) =>
  `${path}|${kind}|${line}`;

const score = (
  path: string,
  kind: (typeof KINDS)[number],
  line: number,
  tag: string
): ComparisonScore =>
  ({
    kind,
    hunk: kind === "hunk" ? `@@ ${line} @@` : undefined,
    path,
    line,
    end_line: line + 2,
    signals: [],
    scores: { gguf_sha256: tag, heads: {}, ui_hidden_probes: [] },
  }) as ComparisonScore;

const file = (path: string, version: number): WorktreeChange => ({
  path,
  old_path: null,
  status: "modified",
  patch: `@@ -1 +1 @@\n-old\n+${path} v${version}`,
  marker: null,
  totals: { additions: 1, deletions: 1, binary_files: 0 },
});

const jobOf = (m: Model): ScoreJob => ({
  scope: `comparison-${m.scope}`,
  files: [...m.versions].map(([path, version]) => file(path, version)),
});

function shown(stream: ScoreStream) {
  return stream.scores
    .map((s) => [unit(s.path, s.kind, s.line), s.scores.gguf_sha256] as const)
    .sort(([a], [b]) => a.localeCompare(b));
}

const expected = (m: Model) =>
  [...m.shown].sort(([a], [b]) => a.localeCompare(b));

test("a rescore keeps what it has not replaced, within one comparison only", () =>
  hegel.test(
    (tc) => {
      const m: Model = {
        scope: 0,
        versions: new Map(PATHS.map((path) => [path, 0])),
        shown: new Map(),
        stale: new Set(),
      };
      let stream = startScores(null, jobOf(m));
      let tags = 0;

      const operations = tc.draw(gs.integers({ minValue: 1, maxValue: 30 }));
      for (let i = 0; i < operations; i++) {
        const operation = tc.draw(
          gs.sampledFrom([
            "arrive",
            "arrive",
            "edit",
            "rescore",
            "remove",
            "restore",
            "switch",
          ] as const)
        );
        const path = tc.draw(gs.sampledFrom(PATHS));

        if (operation === "arrive") {
          const present = [...m.versions.keys()];
          if (!present.length) continue;

          const count = tc.draw(gs.integers({ minValue: 1, maxValue: 4 }));
          const batch = Array.from({ length: count }, () =>
            score(
              tc.draw(gs.sampledFrom(present)),
              tc.draw(gs.sampledFrom(KINDS)),
              tc.draw(gs.integers({ minValue: 1, maxValue: 3 })),
              `tag-${tags++}`
            )
          );
          stream = receiveScores(stream, batch);

          for (const s of batch) {
            if (!m.stale.delete(s.path)) continue;

            for (const key of m.shown.keys())
              if (key.startsWith(`${s.path}|`)) m.shown.delete(key);
          }
          for (const s of batch)
            m.shown.set(unit(s.path, s.kind, s.line), s.scores.gguf_sha256);
        } else if (operation === "switch") {
          m.scope += 1;
          m.shown.clear();
          m.stale.clear();
          stream = startScores(stream, jobOf(m));
        } else {
          const previous = new Map(m.versions);

          if (operation === "edit" && m.versions.has(path))
            m.versions.set(path, (m.versions.get(path) ?? 0) + 1);
          if (operation === "remove") m.versions.delete(path);
          if (operation === "restore" && !m.versions.has(path))
            m.versions.set(path, previous.size);

          stream = startScores(stream, jobOf(m));

          for (const key of m.shown.keys())
            if (!m.versions.has(key.split("|")[0])) m.shown.delete(key);
          for (const each of m.stale)
            if (!m.versions.has(each)) m.stale.delete(each);
          for (const [each, version] of m.versions)
            if (previous.get(each) !== version) m.stale.add(each);
        }

        expect(shown(stream)).toEqual(expected(m));
      }
    },
    { testCases: 300 }
  ));
