import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, it, vi } from "vitest";
import type { Signal } from "../../../../bindings";
import { required } from "../../../../test/required";
import { parsePatch } from "../../../thread/toolChange/diffLineMapper";
import { SelectionDiscussionActionsContext, type DiscussionActions } from "../../selectionDiscussionState";
import { reviewEntry } from "./probeCatalog";
import { ScopedSignalChips } from "./ScopeSignals";

const [file] = parsePatch("diff --git a/a.ts b/a.ts\n--- a/a.ts\n+++ b/a.ts\n@@ -10,2 +10,4 @@\n a\n+b\n+c\n d\n");
const signal: Signal = { head: "aposd_fn", probe: "s6_8_many_edge_case_branches", confidence: 0.86, band: "strong" };
const { probe } = required(reviewEntry(signal.head, signal.probe));
const entity = { kind: "function", path: "a.ts", name: "parse", start: 11, end: 20 } as const;
const discussEntity = vi.fn(async () => undefined);
const actions = { canAsk: true, discussEntity } as unknown as DiscussionActions;
afterEach(() => { cleanup(); discussEntity.mockClear(); });

const renderChips = (discussion: DiscussionActions | null = actions) => {
  render(<SelectionDiscussionActionsContext.Provider value={discussion}><ScopedSignalChips signals={[signal]} entity={entity} file={file} label="Function signals" /></SelectionDiscussionActionsContext.Provider>);
  return screen.getByRole("button", { name: `${probe.label}, strong signal` });
};

it("explains a pinned signal, supports keyboard Escape, and digs deeper into changed lines", async () => {
  const user = userEvent.setup(), chip = renderChips();
  chip.focus();
  await user.keyboard("{Enter}");
  const hint = screen.getByRole("dialog", { name: `${probe.label}: signal hint` });
  expect(hint).toHaveFocus();
  expect(hint).toHaveTextContent(probe.meaning);
  expect(within(hint).getAllByRole("listitem").map((i) => i.textContent)).toEqual(required(probe.review).verify);
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(chip).toHaveFocus();
  await user.click(chip);
  await user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Dig deeper" }));
  const [anchor, discussed, { first, followUp }] = discussEntity.mock.calls[0] as unknown as [{ path: string; side: string; startLine: number; endLine: number }, typeof entity, { first: string; followUp: string }];
  expect(anchor).toMatchObject({ path: "a.ts", side: "new", startLine: 11, endLine: 13 });
  expect(discussed).toEqual(entity);
  for (const q of [first, followUp]) { expect(q).toContain(probe.label); expect(q).not.toMatch(/\d+%/); }
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("hides Dig deeper without discussions and collapses moderate signals behind a count popover", async () => {
  const user = userEvent.setup();
  await user.click(renderChips(null));
  expect(within(screen.getByRole("dialog")).queryByRole("button")).toBeNull();
  cleanup();
  const hidden = ["s2_4_long_function_grown_over_time", "s6_8_null_checks_for_absent_state", "s9_3_repeated_statement_sequences"].map((p): Signal => ({ head: "aposd_fn", probe: p, confidence: 0.6, band: "moderate" }));
  render(<ScopedSignalChips signals={[signal, ...hidden]} entity={entity} file={file} label="Whole file signals" moderateVisible={0} />);
  const btns = within(screen.getByRole("group", { name: "Whole file signals" })).getAllByRole("button");
  expect(btns.map((b) => b.textContent)).toEqual([`${probe.label}, strong signal`, "+3 moderate"]);
  await user.click(required(btns[1]));
  const list = screen.getByRole("dialog", { name: "Whole file signals" });
  const first = required(reviewEntry(required(hidden[0]).head, required(hidden[0]).probe)).probe;
  const item = within(list).getByRole("button", { name: first.label });
  await user.click(item);
  expect(item).toHaveAttribute("aria-expanded", "true");
  expect(list).toHaveTextContent(first.meaning);
});
