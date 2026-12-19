import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, it } from "vitest";
import type { ComparisonScore, Signal } from "../../../bindings";
import { required } from "../../../test/required";
import { parsePatch } from "../../thread/toolChange/diffLineMapper";
import { scoredScopes } from "./scopeSignals";

const FN_SIGNAL: Signal = { head: "aposd_fn", probe: "s6_8_many_edge_case_branches", confidence: 0.9, band: "strong" };
const BLOCK_SIGNAL: Signal = { head: "block_flags", probe: "generated", confidence: 0.9, band: "strong" };
const unit = (kind: "block" | "function", line: number, end_line: number, heads: Record<string, Record<string, number>>, signals: Signal[]): ComparisonScore => ({
  path: "a", kind, line, end_line, scores: { gguf_sha256: "model", ui_hidden_probes: [], heads }, signals,
});
const patchShowing = (shown: number) => {
  const added = Array.from({ length: shown - 1 }, (_, i) => `+${String(i)}\n`).join("");
  const [patch] = parsePatch(`diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -3,1 +3,${String(shown)} @@\n a\n${added}`);
  return new Map([["a", patch]]);
};

it("places each scored scope once, on its first shown line, in any arrival order", () => {
  hegel.test((tc) => {
    const shown = tc.draw(gs.integers({ minValue: 1, maxValue: 8 }));
    const last = 2 + shown;
    const fnStart = tc.draw(gs.integers({ minValue: 1, maxValue: last + 3 }));
    const fnEnd = fnStart + tc.draw(gs.integers({ minValue: 0, maxValue: 6 }));
    const fnFires = tc.draw(gs.booleans());
    const blocks = tc.draw(gs.arrays(gs.record({
      start: gs.integers({ minValue: fnStart, maxValue: fnEnd }),
      length: gs.integers({ minValue: 0, maxValue: 3 }),
      form: gs.floats({ minValue: 0, maxValue: 1 }),
      subject: gs.floats({ minValue: 0, maxValue: 1 }),
      fires: gs.booleans(),
    }), { maxSize: 5 }));
    const units = [
      unit("function", fnStart, fnEnd, { aposd_fn: { s6_8_many_edge_case_branches: 0.9 } }, fnFires ? [FN_SIGNAL] : []),
      ...blocks.map((b, i) => unit("block", b.start, Math.min(fnEnd, b.start + b.length), {
        block_form: { checks: b.form }, block_subject: { [i % 2 ? "none" : "web_serving"]: b.subject }, block_flags: { generated: b.fires ? 0.9 : 0.1 },
      }, b.fires ? [BLOCK_SIGNAL] : [])),
    ];
    const arrival = [...units];
    for (let i = arrival.length - 1; i > 0; i--) {
      const j = tc.draw(gs.integers({ minValue: 0, maxValue: i }));
      [arrival[i], arrival[j]] = [required(arrival[j]), required(arrival[i])];
    }
    const signals = scoredScopes(arrival, patchShowing(shown), () => undefined).get("a") ?? [];
    const anchor = (s: ComparisonScore) => (Math.max(s.line, 3) <= Math.min(s.end_line, last) ? Math.max(s.line, 3) : undefined);
    const firing = units.filter((s) => anchor(s) !== undefined && s.signals.length);
    expect(signals).toHaveLength(firing.length);
    expect(signals.filter((r) => r.scope === "function")).toHaveLength(Number(fnFires && anchor(required(units[0])) !== undefined));
    expect(signals.every((r) => r.signals.every((s) => s === (r.scope === "function" ? FN_SIGNAL : BLOCK_SIGNAL)) && r.anchor === Math.max(r.start, 3) && r.anchor <= r.end)).toBe(true);
    expect(signals.every((r, i) => i === 0 || required(signals[i - 1]).start < r.start || (required(signals[i - 1]).start === r.start && r.scope === "block"))).toBe(true);
  });
});
