import { expect, it } from "vitest";
import type { ComparisonScore } from "../../../bindings";
import { parsePatch } from "../../thread/toolChange/diffLineMapper";
import { blockLabels, paintBlockLabels } from "./blockLabels";

it("matches the first visible line and confidence boundaries regardless of score arrival order", () => {
  const [patch] = parsePatch(
    "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -3,1 +3,2 @@\n a\n+b\n"
  );
  const patches = new Map([["a", patch]]);
  for (const form of [0.499, 0.5, 0.75])
    for (const subject of [0.349, 0.35, 0.9])
      for (const flag of [0.499, 0.5]) {
        const score: ComparisonScore = {
          path: "a",
          kind: "block",
          line: 1,
          end_line: 4,
          scores: {
            gguf_sha256: "model",
            ui_hidden_probes: [],
            heads: {
              block_form: { loop: form },
              block_subject: { input: subject },
              block_flags: { nested: flag },
            },
          },
        };
        const fn: ComparisonScore = {
          ...score,
          kind: "function",
          line: 3,
          scores: {
            ...score.scores,
            heads: {
              aposd_fn: { hidden: 1, s1_2_fn_visible: 0.5 },
              test_case_quality: { tc_missing_assertion: 0.7 },
            },
            ui_hidden_probes: ["hidden"],
          },
        };
        for (const scores of [
          [score, fn],
          [fn, score],
        ]) {
          const labels = blockLabels(scores, patches, () => undefined).get(
            "a"
          )!;
          expect(labels).toHaveLength(1);
          expect(labels[0].anchor).toBe(3);
          expect(labels[0].title).toBe(
            "loop" +
              (form < 0.5 ? " (guess)" : "") +
              (subject >= 0.35 ? " · input" : "")
          );
          expect(labels[0].detail.includes("nested")).toBe(flag >= 0.5);
          expect(labels[0].detail).toContain(
            "APOSD: visible, missing assertion"
          );
          expect(labels[0].detail).not.toContain("hidden");
          const root = document
            .createElement("div")
            .attachShadow({ mode: "open" });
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
        }
      }
});
