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
const entity = {
  kind: "function",
  path: "a.ts",
  name: "parse",
  start: 11,
  end: 20,
} as const;
const discussEntity = vi.fn(async () => undefined);
const actions = { canAsk: true, discussEntity } as unknown as DiscussionActions;

afterEach(() => discussEntity.mockClear());

function renderChips(discussion: DiscussionActions | null = actions) {
  render(
    <SelectionDiscussionActionsContext.Provider value={discussion}>
      <ScopedSignalChips
        signals={[signal]}
        entity={entity}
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
    "Quick heuristic check · Strong signal · this function"
  );
  expect(hint).toHaveTextContent(probe.meaning);
  expect(
    within(hint)
      .getAllByRole("listitem")
      .map((item) => item.textContent)
  ).toEqual(probe.review!.verify);
  expect(hint).toHaveTextContent(probe.review!.guidance);

  await user.click(within(hint).getByRole("button", { name: "Dig deeper" }));
  expect(discussEntity).toHaveBeenCalledTimes(1);
  const [anchor, discussed, { first, followUp }] = discussEntity.mock
    .calls[0] as unknown as [
    { path: string; side: string; startLine: number; endLine: number },
    typeof entity,
    { first: string; followUp: string },
  ];
  // The scope starts at 11; the hunk shows new lines 10–13.
  expect(anchor).toMatchObject({
    path: "a.ts",
    side: "new",
    startLine: 11,
    endLine: 13,
  });
  expect(discussed).toEqual(entity);
  for (const question of [first, followUp]) {
    expect(question).toContain(probe.label);
    expect(question).not.toMatch(/\d+%/);
    for (const check of probe.review!.verify) expect(question).toContain(check);
  }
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

it("keeps a scope's many moderate signals behind a count that lists them in place", async () => {
  const user = userEvent.setup();
  const moderate = (probe: string): Signal => ({
    head: "aposd_fn",
    probe,
    confidence: 0.6,
    band: "moderate",
  });
  const hidden = [
    moderate("s2_4_long_function_grown_over_time"),
    moderate("s6_8_null_checks_for_absent_state"),
    moderate("s9_3_repeated_statement_sequences"),
  ];
  render(
    <ScopedSignalChips
      signals={[signal, ...hidden]}
      entity={entity}
      file={file}
      label="Whole file signals"
      moderateVisible={0}
    />
  );
  const group = screen.getByRole("group", { name: "Whole file signals" });
  const before = within(group).getAllByRole("button");
  // The strong signal keeps its chip; the moderate ones are a count.
  expect(before.map((button) => button.textContent)).toEqual([
    `${probe.label}, strong signal`,
    `+${hidden.length} moderate`,
  ]);
  await user.click(before[1]);
  // The list floats: the row's own chips are as they were.
  expect(within(group).getAllByRole("button")).toHaveLength(2);
  const list = screen.getByRole("dialog", { name: "Whole file signals" });
  expect(
    within(list)
      .getAllByRole("button")
      .map((item) => item.textContent)
  ).toEqual(
    [signal, ...hidden].map((s) => reviewEntry(s.head, s.probe)!.probe.label)
  );
  const first = reviewEntry(hidden[0].head, hidden[0].probe)!.probe;
  const item = within(list).getByRole("button", { name: first.label });
  expect(list).not.toHaveTextContent(first.meaning);
  await user.click(item);
  expect(item).toHaveAttribute("aria-expanded", "true");
  expect(list).toHaveTextContent(first.meaning);
});
