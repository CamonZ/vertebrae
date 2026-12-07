import { render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import type { Signal } from "../../../../bindings";
import { parsePatch } from "../../../thread/toolChange/diffLineMapper";
import {
  SelectionDiscussionActionsContext,
  type DiscussionActions,
} from "../../selectionDiscussionState";
import { reviewEntry } from "./probeCatalog";
import { ScopedSignalChips } from "./ScopeSignals";

const [file] = parsePatch(
  "diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -10,2 +10,4 @@\n a\n+b\n+c\n d\n"
);
const signal: Signal = {
  head: "aposd_fn",
  probe: "s6_8_many_edge_case_branches",
  confidence: 0.86,
  band: "strong",
};
const { probe } = reviewEntry(signal.head, signal.probe)!;
const discuss = vi.fn(async () => true);
const actions = { canAsk: true, discuss } as unknown as DiscussionActions;

afterEach(() => discuss.mockClear());

function renderChips(discussion: DiscussionActions | null = actions) {
  render(
    <SelectionDiscussionActionsContext.Provider value={discussion}>
      <ScopedSignalChips
        signals={[signal]}
        scope={{ start: 11, end: 20 }}
        file={file}
        label="Function signals"
      />
    </SelectionDiscussionActionsContext.Provider>
  );
  return screen.getByRole("button", { name: `${probe.label}, strong signal` });
}

it("explains a pinned signal and digs deeper into the scope's changed lines", async () => {
  const user = userEvent.setup();
  const chip = renderChips();
  expect(chip).toHaveAttribute("aria-haspopup", "dialog");
  await user.click(chip);
  expect(chip).toHaveAttribute("aria-expanded", "true");
  const hint = screen.getByRole("dialog", {
    name: `${probe.label}: signal hint`,
  });
  expect(hint).toHaveFocus();
  expect(hint).toHaveTextContent(
    "Quick heuristic check · Strong confidence (86%) · this function"
  );
  expect(hint).toHaveTextContent(probe.meaning);
  expect(
    within(hint)
      .getAllByRole("listitem")
      .map((item) => item.textContent)
  ).toEqual(probe.review!.verify);
  expect(hint).toHaveTextContent(probe.review!.guidance);

  await user.click(within(hint).getByRole("button", { name: "Dig deeper" }));
  expect(discuss).toHaveBeenCalledTimes(1);
  const [anchor, question] = discuss.mock.calls[0] as unknown as [
    { path: string; side: string; startLine: number; endLine: number },
    string,
  ];
  // The scope starts at 11; the hunk shows new lines 10–13.
  expect(anchor).toMatchObject({
    path: "a.ts",
    side: "new",
    startLine: 11,
    endLine: 13,
  });
  expect(question).toContain(probe.label);
  for (const check of probe.review!.verify) expect(question).toContain(check);
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("opens from the keyboard and returns focus on Escape", async () => {
  const user = userEvent.setup();
  const chip = renderChips();
  chip.focus();
  await user.keyboard("{Enter}");
  expect(screen.getByRole("dialog")).toHaveFocus();
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(chip).toHaveFocus();
  expect(chip).toHaveAttribute("aria-expanded", "false");
});

it("offers no Dig deeper where inline discussions are unavailable", async () => {
  const user = userEvent.setup();
  await user.click(renderChips(null));
  const hint = screen.getByRole("dialog");
  expect(hint).toHaveTextContent(probe.meaning);
  expect(within(hint).queryByRole("button")).toBeNull();
});
