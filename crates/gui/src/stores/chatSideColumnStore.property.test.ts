import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import {
  openingSection,
  SIDE_SECTIONS,
  type SideCounts,
  type SideSection,
} from "./chatSideColumnStore";

const count = gs.oneOf(
  gs.just(null),
  gs.integers({ minValue: 0, maxValue: 3 })
);

const drawCounts = (tc: hegel.TestCase): SideCounts => ({
  changes: tc.draw(count),
  discussions: tc.draw(gs.integers({ minValue: 0, maxValue: 3 })),
  background: tc.draw(gs.integers({ minValue: 0, maxValue: 3 })),
});

const drawRemembered = (tc: hegel.TestCase) =>
  tc.draw(gs.sampledFrom<SideSection | null>([null, ...SIDE_SECTIONS]));

const withCheckout = (checkout: boolean) => (section: SideSection) =>
  section !== "changes" || checkout;

test("a remembered section the chat can still show is where the column opens", () => {
  hegel.test((tc) => {
    const remembered = drawRemembered(tc);
    const available = withCheckout(tc.draw(gs.booleans()));
    tc.assume(remembered !== null && available(remembered));

    expect(openingSection(remembered, drawCounts(tc), available)).toBe(
      remembered
    );
  });
});

test("a chat with a checkout and nothing remembered opens on Changes, loaded or not", () => {
  hegel.test((tc) => {
    expect(openingSection(null, drawCounts(tc), withCheckout(true))).toBe(
      "changes"
    );
  });
});

test("whether Changes has loaded never decides where the column opens", () => {
  hegel.test((tc) => {
    const remembered = drawRemembered(tc);
    const available = withCheckout(tc.draw(gs.booleans()));
    const counts = drawCounts(tc);
    const loaded = tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));

    expect(
      openingSection(remembered, { ...counts, changes: null }, available)
    ).toBe(
      openingSection(remembered, { ...counts, changes: loaded }, available)
    );
  });
});

test("without a checkout the column opens on the earliest section with content, if any", () => {
  hegel.test((tc) => {
    const remembered = tc.draw(
      gs.sampledFrom<SideSection | null>([null, "changes"])
    );
    const counts = drawCounts(tc);
    const opened = openingSection(remembered, counts, withCheckout(false));
    const withContent = (["discussions", "background"] as const).filter(
      (section) => (counts[section] ?? 0) > 0
    );

    expect(opened).toBe(withContent[0] ?? "discussions");
  });
});
