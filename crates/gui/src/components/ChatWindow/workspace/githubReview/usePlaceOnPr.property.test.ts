/**
 * Where some lines sit on the PR (154704b4, criterion 2): a mapping onto the
 * PR's side is the oracle. Lines that map open are placed there; lines that
 * differ are unpublished (push them); a check that could not run (the PR
 * head not fetched, or Git failing) is unavailable. The two unplaced
 * outcomes always say different things.
 */
import { expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ReviewMappingStatus } from "../../../../bindings";
import { placeOf, unplacedReason } from "./usePlaceOnPr";

const QUERY = { path: "src/lib.rs", side: "RIGHT" as const };
const lines = (start: number, end: number) =>
  Array.from({ length: end - start + 1 }, (_, i) => start + i);

it("places open lines, asks to push changed ones, and says why when the check could not run", () =>
  { hegel.test(
    (tc) => {
      const failed = tc.draw(gs.booleans());
      const status = tc.draw(
        gs.sampledFrom<ReviewMappingStatus>(["open", "outdated", "unavailable"])
      );
      const line = tc.draw(
        gs.oneOf(gs.just(null), gs.integers({ minValue: 1, maxValue: 40 }))
      );
      const startLine = tc.draw(
        gs.oneOf(gs.just(null), gs.integers({ minValue: 1, maxValue: 40 }))
      );
      const place = placeOf(QUERY, failed ? null : { status, startLine, line });
      // The PR lines a mapping covers, by line: none unless it mapped open.
      const covered =
        failed || status !== "open" || line === null
          ? []
          : lines(Math.min(startLine ?? line, line), line);
      if (place.kind === "published") {
        // A new thread goes on exactly the covered lines, of the same file
        // and side, in GitHub's form (no start for one line).
        expect(place.place).toMatchObject(QUERY);
        const { startLine: start, line: end } = place.place;
        expect(start === null || start < end).toBe(true);
        expect(lines(start ?? end, end)).toEqual(covered);
      } else {
        expect(covered).toEqual([]);
        // Pushing helps only when Git could read the PR's side.
        const checked = !failed && status !== "unavailable";
        expect(place.kind).toBe(checked ? "unpublished" : "unavailable");
      }
    },
    { testCases: 200 }
  ); });

it("says different things for an unpublished line and an unfetched PR head", () => {
  const unpublished = unplacedReason({ kind: "unpublished" }, 7);
  const unavailable = unplacedReason({ kind: "unavailable" }, 7);
  expect(unpublished).not.toBe(unavailable);
  expect(unpublished).toMatch(/push them first/);
  expect(unavailable).toMatch(/fetch them/);
  expect(unavailable).not.toMatch(/push/);
});
