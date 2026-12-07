import { expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ComparisonScore, Signal } from "../../../bindings";
import { parsePatch } from "../../thread/toolChange/diffLineMapper";
import { paintBlockLabels, scoredScopes } from "./blockLabels";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

/** A hunk showing new lines 3..(2 + shown): one context line, then additions. */
function patchShowing(shown: number) {
  const added = Array.from({ length: shown - 1 }, (_, i) => `+${i}\n`).join("");
  const [patch] = parsePatch(
    `diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -3,1 +3,${shown} @@\n a\n${added}`
  );
  return new Map([["a", patch]]);
}

const signal = (head: string, probe: string): Signal => ({
  head,
  probe,
  confidence: 0.9,
  band: "strong",
});

const FN_SIGNAL = signal("aposd_fn", "s6_8_many_edge_case_branches");
const BLOCK_SIGNAL = signal("block_flags", "generated");

function unit(
  kind: "block" | "function",
  line: number,
  end_line: number,
  heads: Record<string, Record<string, number>>,
  signals: Signal[]
): ComparisonScore {
  return {
    path: "a",
    kind,
    line,
    end_line,
    scores: { gguf_sha256: "model", ui_hidden_probes: [], heads },
    signals,
  };
}

it("places each scored scope once, on its first shown line, in any arrival order", () =>
  hegel.test((tc) => {
    const shown = tc.draw(gs.integers({ minValue: 1, maxValue: 8 }));
    const last = 2 + shown;
    const span = gs.integers({ minValue: 1, maxValue: last + 3 });
    const fnStart = tc.draw(span);
    const fnEnd = fnStart + tc.draw(gs.integers({ minValue: 0, maxValue: 6 }));
    const fnFires = tc.draw(gs.booleans());
    // Blocks inside the function, so each overlaps it.
    const blocks = tc.draw(
      gs.arrays(
        gs.record({
          start: gs.integers({ minValue: fnStart, maxValue: fnEnd }),
          length: gs.integers({ minValue: 0, maxValue: 3 }),
          form: gs.floats({ minValue: 0, maxValue: 1 }),
          subject: gs.floats({ minValue: 0, maxValue: 1 }),
          fires: gs.booleans(),
        }),
        { maxSize: 5 }
      )
    );
    const units = [
      unit(
        "function",
        fnStart,
        fnEnd,
        { aposd_fn: { s6_8_many_edge_case_branches: 0.9 } },
        fnFires ? [FN_SIGNAL] : []
      ),
      ...blocks.map((block, i) =>
        unit(
          "block",
          block.start,
          Math.min(fnEnd, block.start + block.length),
          {
            block_form: { checks: block.form },
            block_subject: { [i % 2 ? "none" : "web_serving"]: block.subject },
            block_flags: { generated: block.fires ? 0.9 : 0.1 },
          },
          block.fires ? [BLOCK_SIGNAL] : []
        )
      ),
    ];
    const arrival = [...units];
    for (let i = arrival.length - 1; i > 0; i--) {
      const j = tc.draw(gs.integers({ minValue: 0, maxValue: i }));
      [arrival[i], arrival[j]] = [arrival[j], arrival[i]];
    }

    const result = scoredScopes(arrival, patchShowing(shown), () => undefined);
    const { labels = [], signals = [] } = result.get("a") ?? {};

    // Reference: the first shown line inside a unit, if any.
    const anchor = (score: ComparisonScore) => {
      const start = Math.max(score.line, 3);
      return start <= Math.min(score.end_line, last) ? start : undefined;
    };
    const visible = units.filter((score) => anchor(score) !== undefined);
    const firing = visible.filter((score) => score.signals.length);
    check(
      signals.length === firing.length,
      `${signals.length} signal rows for ${firing.length} firing scopes`
    );
    check(
      signals.filter((row) => row.scope === "function").length ===
        Number(fnFires && anchor(units[0]) !== undefined),
      "function signals not shown exactly once at function scope"
    );
    check(
      signals.every(
        (row) =>
          row.signals.every((s) =>
            row.scope === "function" ? s === FN_SIGNAL : s === BLOCK_SIGNAL
          ) &&
          row.anchor === Math.max(row.start, 3) &&
          row.anchor <= row.end
      ),
      "a signal row is misplaced or carries another scope's signals"
    );
    check(
      signals.every(
        (row, i) =>
          i === 0 ||
          signals[i - 1].start < row.start ||
          (signals[i - 1].start === row.start && row.scope === "block")
      ),
      "signal rows are not in source order with functions first"
    );

    const shownBlocks = blocks.flatMap((block, i) =>
      anchor(units[i + 1]) === undefined ? [] : [{ ...block, i }]
    );
    check(labels.length === shownBlocks.length, "a shown block lacks a label");
    // Blocks may share a range, so a label need only agree with one of them.
    const agrees = (
      label: (typeof labels)[number],
      block: (typeof shownBlocks)[number]
    ) => {
      const subject = block.i % 2 ? undefined : block.subject;
      return (
        units[block.i + 1].line === label.start &&
        units[block.i + 1].end_line === label.end &&
        label.title.startsWith("checks") &&
        label.title.includes("(guess)") === block.form < 0.5 &&
        label.title.includes("web serving") ===
          (subject !== undefined && subject >= 0.35)
      );
    };
    for (const label of labels) {
      check(
        shownBlocks.some((block) => agrees(label, block)),
        `label ${label.title} agrees with no block's descriptors`
      );
      check(
        !/generated|edge-case/.test(label.title + label.detail),
        "a review signal leaked into an orientation label"
      );
    }
  }));

it("reconciles painted labels with recycled rows", () => {
  const { labels } = scoredScopes(
    [unit("block", 1, 4, { block_form: { checks: 0.75 } }, [])],
    patchShowing(2),
    () => undefined
  ).get("a")!;
  expect(labels).toHaveLength(1);
  const root = document.createElement("div").attachShadow({ mode: "open" });
  root.innerHTML =
    '<div data-code data-unified><div data-content><div data-line-index="0,0"><button>Review thread</button>source</div></div></div>';
  const diff = { getLineIndex: () => [0, 0] };
  paintBlockLabels(root, diff, labels);
  const host = root.querySelector("[data-scored-block]")!;
  const disclosure = host.shadowRoot!.querySelector("details")!;
  disclosure.open = true;
  paintBlockLabels(root, diff, labels);
  expect(root.querySelectorAll("[data-scored-block]")).toHaveLength(1);
  expect(host.shadowRoot!.querySelector("details")).toBe(disclosure);
  expect(disclosure.open).toBe(true);
  expect(host.nextElementSibling?.textContent).toBe("Review thread");
  paintBlockLabels(root, diff, []);
  expect(root.textContent).toBe("Review threadsource");
});
