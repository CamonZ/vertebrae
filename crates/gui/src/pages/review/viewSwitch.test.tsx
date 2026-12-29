import { fireEvent, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { CommandPalette } from "../../components/CommandPalette";
import type { AllChangesViewProps } from "../../components/ChatWindow/workspace/AllChangesView";
import { localServerRpcResult } from "../../localServerClient";
import { useUIStore } from "../../stores/uiStore";
import { initializeProjectScope } from "../../stores/projectSelection";
import { comment, Daemon, type Files } from "../../test/fakeReviews";
import { openReviewPage } from "../../test/openReviewPage";
import { testProjectScope } from "../../test/projectScope";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));

/** What the diff was last given, and the line it says is at its top. */
let diff: AllChangesViewProps | null = null;
let topLine: { path: string; line: number; side: "new" } | null = null;
vi.mock("../../components/ChatWindow/workspace/AllChangesView", () => ({
  default: (props: AllChangesViewProps) => {
    diff = props;
    if (props.viewportRef) props.viewportRef.current = () => topLine;
    return <div className="changes-code-view" />;
  },
}));

const FILES: Files = { "a.rs": ["one", "two"], "b.rs": ["three"] };
const tab = (name: RegExp) => screen.getByRole("radio", { name });
const explainer = () => screen.findByRole("region", { name: "Explainer" });
const changes = () => screen.findByRole("region", { name: "Changes" });
const position = () => screen.getByText(/^Hunk \d/).textContent;

async function open(daemon = new Daemon(FILES)) {
  openReviewPage(daemon, undefined, <CommandPalette />);
  const page = await explainer();
  await waitFor(() => {
    expect(page).toHaveFocus();
  });
  return userEvent.setup();
}

async function pick(user: ReturnType<typeof userEvent.setup>, label: string) {
  await user.keyboard("{Meta>}k{/Meta}");
  await user.click(screen.getByRole("option", { name: new RegExp(label) }));
}

beforeEach(() => {
  initializeProjectScope(testProjectScope);
  Element.prototype.scrollIntoView = vi.fn();
});

afterEach(() => {
  useUIStore.getState().closePalette();
  diff = null;
  topLine = null;
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
});

test.each([
  [
    "the key",
    (user: ReturnType<typeof userEvent.setup>) => user.keyboard("e"),
    (user: ReturnType<typeof userEvent.setup>) => user.keyboard("e"),
  ],
  [
    "the palette",
    (user: ReturnType<typeof userEvent.setup>) => pick(user, "Go to Changes"),
    (user: ReturnType<typeof userEvent.setup>) => pick(user, "Go to Explainer"),
  ],
  [
    "a click",
    (user: ReturnType<typeof userEvent.setup>) => user.click(tab(/^Changes/)),
    (user: ReturnType<typeof userEvent.setup>) => user.click(tab(/^Explainer/)),
  ],
])(
  "switching by %s gives the opened view the keys",
  async (_, toChanges, toExplainer) => {
    const user = await open();

    await toChanges(user);
    expect(await changes()).toHaveFocus();
    await user.keyboard("v");
    expect(position()).toBe("Hunk 2 of 3 · 1 reviewed");

    await toExplainer(user);
    expect(await explainer()).toHaveFocus();
    await toChanges(user);
    expect(await changes()).toHaveFocus();
    expect(position()).toBe("Hunk 2 of 3 · 1 reviewed");
  }
);

test("the key works from the header and with the focus nowhere, but not with a modifier", async () => {
  const user = await open();
  screen.getByRole("button", { name: "← Reviews" }).focus();
  await user.keyboard("e");
  expect(await changes()).toHaveFocus();

  (document.activeElement as HTMLElement).blur();
  await user.keyboard("e");
  expect(await explainer()).toHaveFocus();

  await user.keyboard("{Meta>}e{/Meta}{Shift>}E{/Shift}");
  expect(tab(/^Explainer/)).toBeChecked();
});

test("choosing the view that is open gives it the keys", async () => {
  const user = await open();
  screen.getByRole("button", { name: "← Reviews" }).focus();
  await pick(user, "Go to Explainer");
  expect(await explainer()).toHaveFocus();
  expect(tab(/^Explainer/)).toBeChecked();
});

test("the palette opens on this review, and shows the key that leads to the other view", async () => {
  const user = await open();
  await user.keyboard("{Meta>}k{/Meta}");

  expect(screen.getByRole("tab", { name: "This review" })).toHaveAttribute(
    "aria-selected",
    "true"
  );
  const items = screen.getAllByRole("option").map((item) => item.textContent);
  expect(items).toEqual(["Go to Explainer", "Go to Changese", "Write story", "RefreshRead GitHub and fetch the remote now", "Set up dictation", "New review"]);
});

test("a review without changes has no other view to go to", async () => {
  openReviewPage(new Daemon({}), undefined, <CommandPalette />);
  await screen.findByText("No changes");
  await userEvent.keyboard("e{Meta>}k{/Meta}");
  expect(screen.queryByRole("tab", { name: "This review" })).toBeNull();
});

test("the code opens again on the chunk and line it was left on, also on newer code", async () => {
  const daemon = new Daemon(FILES);
  const user = await open(daemon);
  await user.keyboard("e");
  await changes();
  await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
  topLine = { path: "a.rs", line: 21, side: "new" };
  await user.keyboard("e");
  await explainer();
  await user.keyboard("e");

  await changes();
  expect(position()).toBe("Hunk 2 of 3 · 0 reviewed");
  expect(diff?.jumpTarget).toMatchObject({ ...topLine, keep: true });
  expect(diff?.jumpTarget).not.toHaveProperty("smooth");

  await user.keyboard("e");
  await explainer();
  topLine = null;
  daemon.move({ "a.rs": ["zero", "one", "two"], "b.rs": ["three"] });
  await screen.findByText("Changes · 4 chunks");
  await user.keyboard("e");
  await changes();
  await waitFor(() => {
    expect(position()).toBe("Hunk 3 of 4 · 0 reviewed");
  });
  expect(diff?.jumpTarget).toMatchObject({
    path: "a.rs",
    line: 41,
    side: "new",
  });
});

test("the explainer opens again where it was scrolled to", async () => {
  const user = await open();
  (await explainer()).scrollTop = 120;
  await user.keyboard("e");
  await changes();
  await user.keyboard("e");
  expect((await explainer()).scrollTop).toBe(120);
});

test("a comment opened from the explainer keeps the reader's place in the list of comments when its code is open", async () => {
  const daemon = new Daemon(FILES);
  daemon.outside.open();
  daemon.outside.threads = [comment("t1", "Why retry?")];
  const user = await open(daemon);
  await user.click(
    await screen.findByRole("button", { name: "1 open comment" })
  );
  await user.click(await screen.findByRole("button", { name: /Why retry/ }));
  expect(await changes()).toHaveFocus();

  const entry = screen.getByRole("button", { name: /Why retry/ });
  entry.focus();
  fireEvent.click(entry);
  expect(entry).toHaveFocus();
});
