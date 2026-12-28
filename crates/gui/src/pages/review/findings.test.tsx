import { cleanup, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { AllChangesViewProps } from "../../components/ChatWindow/workspace/AllChangesView";
import { localServerRpcResult } from "../../localServerClient";
import { initializeProjectScope } from "../../stores/projectSelection";
import { finding } from "../../test/fakeFindings";
import { check, comment, Daemon, type Files } from "../../test/fakeReviews";
import { openReviewPage as open, showChanges } from "../../test/openReviewPage";
import { testProjectScope } from "../../test/projectScope";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));

/** What the diff was last given; its cards are drawn under its name. */
let diff: AllChangesViewProps | null = null;
vi.mock("../../components/ChatWindow/workspace/AllChangesView", () => ({
  default: (props: AllChangesViewProps) => {
    diff = props;
    const notes = [...(props.notes?.byPath ?? [])];
    return (
      <div className="changes-code-view">
        {notes.map(([path, lines]) => (
          <section key={path} aria-label={path}>
            {lines.map(({ line, id }) => <div key={id} data-line={line}>{props.notes?.render(id)}</div>)}
          </section>
        ))}
      </div>
    );
  },
}));

/** The hunks of a file are on lines 1, 21, …. */
const FILES: Files = { "a.rs": ["one", "two"], "b.rs": ["three"] };
const list = async () => within(await screen.findByRole("region", { name: "What to check" }));
const named = (key: string) => ({ name: `Finding: Title ${key}` });
const row = async (key: string) => within(await (await list()).findByRole("article", named(key)));
const card = async (key: string) => within(await screen.findByRole("article", named(key)));
const reason = () => screen.getByRole("textbox", { name: "Why it does not apply" });
const cards = () => screen.queryAllByRole("article").map((each) => each.getAttribute("aria-label"));

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  cleanup();
  diff = null;
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

test("what to check has the pull request's word first, then the open findings, then what nobody tried", async () => {
  const daemon = new Daemon(FILES);
  daemon.outside.open();
  daemon.outside.checks = [check("lint", "failed")];
  daemon.outside.threads = [comment("t1", "Why retry?")];
  daemon.tell({ Spinning: [0, 1, 2] }, { unverified: ["Linux"] });
  daemon.findings = [
    finding("bad", { kind: "in_place", line: 21 }, { severity: "high" }),
    finding("lost", { kind: "gone" }),
    finding("broad", { kind: "whole_change" }, { severity: "low" }),
    finding("done", { kind: "gone" }, { status: { kind: "fixed", by: "ci", note: null } }),
  ];
  open(daemon);

  const checks = await list();
  await checks.findByText("lint");
  await checks.findByText("Why retry?");
  const rows = checks.getAllByRole("listitem").filter((each) => !each.closest("details"));
  expect(rows.map((each) => each.textContent)).toEqual([
    expect.stringContaining("lint"),
    expect.stringContaining("Why retry?"),
    "HighTitle bada.rs L21",
    "MediumTitle lostIts code is gone",
    "LowTitle broadAbout the whole change",
    expect.stringContaining("Linux"),
  ]);
  expect(checks.queryByText(/^No open findings/)).toBeNull();
  // Closed ones are folded away.
  expect(checks.getByText("1 closed finding")).toBeVisible();
  expect(checks.getByText("Title done")).not.toBeVisible();
});

test("each open finding on a line the diff shows is a card there, and the list leads to it", async () => {
  const daemon = new Daemon(FILES);
  daemon.findings = [
    finding("here", { kind: "in_place", line: 21 }, { suggested_fix: "Spin less.", evidence: "`cargo test` fails" }),
    finding("edited", { kind: "changed", line: 1 }, { path: "b.rs" }),
    finding("outside", { kind: "in_place", line: 12 }),
    finding("lost", { kind: "gone" }),
    finding("closed", { kind: "in_place", line: 1 }, { status: { kind: "withdrawn" } }),
  ];
  open(daemon);

  expect((await row("outside")).queryByRole("button", { name: /L12/ })).toBeNull();
  expect((await row("outside")).getByText("a.rs L12")).toBeVisible();
  await userEvent.click((await row("here")).getByRole("button", { name: "a.rs L21" }));

  const here = await card("here");
  expect(diff?.jumpTarget).toMatchObject({ path: "a.rs", side: "new", line: 21 });
  expect(diff?.notes?.byPath).toEqual(new Map([
    ["a.rs", [{ line: 21, id: "finding-here" }]],
    ["b.rs", [{ line: 1, id: "finding-edited" }]],
  ]));
  for (const text of ["Problem here", "Spin less.", "cargo test", "Behaviour, from code review"])
    expect(here.getByText(text)).toBeVisible();
  expect(here.queryByText(/changed since/)).toBeNull();
  expect((await card("edited")).getByText("The code here changed since it was reported.")).toBeVisible();
});

test("a finding is dismissed with a reason, and reopened", async () => {
  const daemon = new Daemon(FILES);
  daemon.findings = [finding("one", { kind: "in_place", line: 1 })];
  open(daemon);
  await showChanges();
  const user = userEvent.setup();

  await user.click((await card("one")).getByRole("button", { name: "Dismiss" }));
  expect(reason()).toHaveFocus();
  expect(screen.getByRole("button", { name: "Dismiss" })).toBeDisabled();
  await user.keyboard("  {Enter}");
  expect(daemon.calls("dismiss_review_finding")).toHaveLength(0);
  await user.keyboard("{Escape}");
  expect(screen.getByRole("button", { name: "Dismiss" })).toHaveFocus();

  await user.keyboard("{Enter}");
  await user.type(reason(), " Never null {Enter}");
  await waitFor(() => { expect(cards()).toEqual([]); });
  expect(daemon.calls("dismiss_review_finding").at(0)?.[1]).toEqual({ review_id: "r1", finding_id: "finding-one", reason: "Never null" });
  // The card took the focus with it.
  await waitFor(() => { expect(screen.getByRole("region", { name: "Changes" })).toHaveFocus(); });

  await user.click(screen.getByRole("radio", { name: "Explainer" }));
  const checks = await list();
  expect(checks.getByText("No open findings. That does not prove the change correct.")).toBeVisible();
  await user.click(checks.getByText("1 closed finding"));
  await user.click((await row("one")).getByRole("button", { name: /Title one/ }));
  expect((await row("one")).getByText("Dismissed by you: Never null")).toBeVisible();
  await user.click((await row("one")).getByRole("button", { name: "Reopen" }));
  await waitFor(() => { expect(checks.queryByText("1 closed finding")).toBeNull(); });
  expect(daemon.calls("reopen_review_finding")).toHaveLength(1);
  expect(checks.getByText("Title one")).toBeVisible();
});

test("a dismissal that is not saved says so and keeps the reason", async () => {
  const daemon = new Daemon(FILES);
  daemon.failing.set("dismiss_review_finding", "disk full");
  daemon.findings = [finding("one", { kind: "whole_change" })];
  open(daemon);
  await userEvent.click((await row("one")).getByRole("button", { name: /Title one/ }));
  await userEvent.click((await row("one")).getByRole("button", { name: "Dismiss" }));
  await userEvent.type(reason(), "Not ours{Enter}");

  expect(await screen.findByRole("alert")).toHaveTextContent("It was not dismissed: disk full");
  expect(reason()).toHaveValue("Not ours");
});

test("findings move with the branch, and stay listed when it changes nothing", async () => {
  const daemon = new Daemon(FILES);
  daemon.findings = [finding("one", { kind: "in_place", line: 1 })];
  open(daemon);
  await showChanges();
  await card("one");

  daemon.findings = [finding("one", { kind: "changed", line: 21 })];
  daemon.move({ "a.rs": ["other", "two"] });
  await waitFor(() => { expect(diff?.notes?.byPath.get("a.rs")).toEqual([{ line: 21, id: "finding-one" }]); });

  daemon.findings = [finding("one", { kind: "gone" })];
  daemon.move({});
  await screen.findByText("No changes");
  cleanup();
  open(daemon);
  expect(await (await row("one")).findByText("Its code is gone")).toBeVisible();
});

test("an outcome says who closed it, and a fix that nothing checked it", async () => {
  const daemon = new Daemon(FILES);
  daemon.findings = [
    finding("fixed", { kind: "gone" }, { status: { kind: "fixed", by: "agent", note: "Now `spin`s once." } }),
    finding("withdrawn", { kind: "gone" }, { status: { kind: "withdrawn" } }),
  ];
  open(daemon);
  await userEvent.click(await (await list()).findByText("2 closed findings"));
  for (const key of ["fixed", "withdrawn"])
    await userEvent.click((await row(key)).getByRole("button", { name: new RegExp(`Title ${key}`) }));

  expect((await row("fixed")).getByText("Fixed by agent. Nothing has checked it yet.")).toBeVisible();
  expect((await row("fixed")).getByText("spin")).toBeVisible();
  expect((await row("withdrawn")).getByText("Its source no longer reports it.")).toBeVisible();
});
