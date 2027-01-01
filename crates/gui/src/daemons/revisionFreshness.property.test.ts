import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { expect, test } from "vitest";
import type { RevisionRelation, TargetObservation } from "../bindings";
import { describeFreshness } from "./revisionFreshness";

const COMMITS = ["a", "b", "c"].map((digit) => digit.repeat(40));
const count = gs.integers({ minValue: 1, maxValue: 3 });

/** What only the commit and only the target have; null when that is unknown. */
type Difference = { ahead: number; behind: number } | null;

function relationOf(difference: Difference): RevisionRelation {
  if (!difference) return { kind: "not_found" };
  const { ahead, behind } = difference;
  if (ahead && behind) return { kind: "diverged", ahead, behind };
  if (ahead) return { kind: "ahead", ahead };
  return behind ? { kind: "behind", behind } : { kind: "equal" };
}

test("says of each commit only what was found out about that commit", () => {
  hegel.test((tc) => {
    const some = () => (tc.draw(gs.booleans()) ? tc.draw(count) : 0);
    const known = new Map<string, Difference>();
    for (const commit of COMMITS) {
      if (tc.draw(gs.booleans())) {
        known.set(commit, tc.draw(gs.booleans()) ? { ahead: some(), behind: some() } : null);
      }
    }
    const target: TargetObservation = {
      state: "fetched",
      branch: "main",
      revision: "f".repeat(40),
      fetched_at: "2026-12-31T10:00:00Z",
      compared: [...known].map(([revision, difference]) => ({ revision, relation: relationOf(difference) })),
    };

    for (const commit of COMMITS) {
      const said = describeFreshness(target, commit);
      const difference = known.get(commit);

      expect(said.startsWith("Comparing")).toBe(difference === undefined);
      expect(said.startsWith("Freshness unknown")).toBe(difference === null);
      if (difference) {
        const { ahead, behind } = difference;
        expect(said === "Up to date with main").toBe(ahead + behind === 0);
        expect(said.match(/\d+/g) ?? []).toEqual([ahead, behind].filter(Boolean).map(String));
        expect(said.includes("ahead")).toBe(ahead > 0);
        expect(said.includes("behind")).toBe(behind > 0);
      }
    }
  });
});
