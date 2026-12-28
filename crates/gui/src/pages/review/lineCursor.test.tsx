import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { finding } from "../../test/fakeFindings";
import { seen } from "../../test/fakeCodeView";
import { comment, Daemon, type Files } from "../../test/fakeReviews";
import {
  cleanUp,
  FILES,
  open,
  prepare,
  reading,
} from "../../test/openDiscussions";
import { showChanges } from "../../test/openReviewPage";
import { changesCursor } from "../../stores/uiSelectors";
import { cursorKey } from "./lineCursor";

vi.mock("../../localServerClient", async (original) => ({
  ...(await original<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
vi.mock("@pierre/diffs/react", async (original) => ({
  ...(await original<typeof import("@pierre/diffs/react")>()),
  ...(await import("../../test/fakeCodeView")),
}));

/** A file's hunks are on lines 1, 21, …: one line removed, one added. */
const line = (path: string, start: number, side = "additions") => ({
  id: path,
  range: { start, end: start, side },
});
const diff = () => screen.getByRole("group", { name: "Code diff selection" });
const position = () => screen.getByText(/^Hunk \d/).textContent;
const composer = () =>
  screen.queryByRole("textbox", { name: "New selection discussion" });

async function openCode(daemon = new Daemon(FILES)) {
  open(daemon);
  await reading();
  await waitFor(() => {
    expect(diff()).toHaveFocus();
  });
  return userEvent.setup();
}

beforeEach(prepare);
afterEach(() => {
  cleanUp();
  usePreferencesStore.getState().resetDiffPreferences();
  seen.selected = null;
  seen.scrollTo.mockReset();
});

test("the code opens on a line, and the arrows go on from it into the next chunk and file and back", async () => {
  const user = await openCode();
  expect(seen.selected).toEqual(line("a.rs", 1, "deletions"));

  await user.keyboard("{ArrowDown}");
  expect(seen.selected).toEqual(line("a.rs", 1));
  expect(seen.scrollTo).toHaveBeenLastCalledWith(
    expect.objectContaining({ id: "a.rs", lineNumber: 1, align: "nearest" })
  );
  expect(position()).toBe("Hunk 1 of 3 · 0 reviewed");
  // The unchanged lines left out between two chunks are a stop: ↵ shows them.
  await user.keyboard("{ArrowDown}");
  expect(diff()).toHaveAttribute("data-line-cursor", "gap");
  expect(position()).toBe("Hunk 1 of 3 · 0 reviewed");
  await user.keyboard("{ArrowDown}");
  expect(seen.selected).toEqual(line("a.rs", 21, "deletions"));
  expect(position()).toBe("Hunk 2 of 3 · 0 reviewed");
  await user.keyboard("{ArrowDown}{ArrowDown}");
  expect(seen.selected).toEqual(line("b.rs", 1, "deletions"));
  expect(position()).toBe("Hunk 3 of 3 · 0 reviewed");
  await user.keyboard("{ArrowUp}");
  expect(seen.selected).toEqual(line("a.rs", 21));
  expect(position()).toBe("Hunk 2 of 3 · 0 reviewed");

  // The mark goes on the chunk the line is in.
  await user.keyboard("v");
  expect(position()).toBe("Hunk 3 of 3 · 1 reviewed");
  expect(seen.selected).toEqual(line("b.rs", 1, "deletions"));
});

test.each(["unified", "split"] as const)(
  "holding down passes files without lines and folded ones, to the last line (%s)",
  async (diffStyle) => {
    usePreferencesStore.getState().setDiffPreferences({ diffStyle });
    const files: Files = {
      "a.rs": ["one"],
      "b.rs": ["two"],
      "big.bin": ["-"],
      "c.rs": ["three", "four"],
      "z.bin": ["-"],
    };
    const daemon = new Daemon(files);
    daemon.binary = new Set(["big.bin", "z.bin"]);
    const user = await openCode(daemon);
    expect(position()).toBe("Hunk 1 of 6 · 0 reviewed");
    expect(seen.selected).toBeNull();
    await user.keyboard("{ArrowUp}");
    expect(seen.selected).toBeNull();

    await user.click(
      screen.getByRole("button", { name: "Toggle diff for b.rs" })
    );
    act(() => {
      diff().focus();
    });
    await user.keyboard("{ArrowDown>12/}");
    expect(seen.selected).toEqual(line("c.rs", 21));
    expect(position()).toBe("Hunk 6 of 6 · 0 reviewed");
    await user.keyboard("{ArrowUp>12/}");
    expect(seen.selected).toMatchObject({ id: "a.rs", range: { start: 1 } });
  }
);

test("folding the file the line is in goes on to the next one", async () => {
  const user = await openCode();
  await user.click(
    screen.getByRole("button", { name: "Toggle diff for a.rs" })
  );
  expect(seen.selected).toEqual(line("b.rs", 1, "deletions"));
  await user.keyboard("{ArrowDown}");
  expect(diff()).toHaveFocus();
  expect(seen.selected).toEqual(line("b.rs", 1, "deletions"));

  await user.click(
    screen.getByRole("button", { name: "Toggle diff for a.rs" })
  );
  await user.click(
    screen.getByRole("button", { name: "Toggle diff for b.rs" })
  );
  expect(seen.selected).toEqual(line("a.rs", 21));
});

test("c asks about the line at once, also from beside the diff", async () => {
  const user = await openCode();
  await user.keyboard("{ArrowDown}c");
  expect(composer()).toHaveFocus();
  await user.keyboard("{Escape}");
  expect(composer()).toBeNull();
  await user.keyboard("{ArrowDown}{ArrowDown}");
  expect(seen.selected).toEqual(line("a.rs", 21, "deletions"));

  screen.getByRole("button", { name: "Jump to a.rs" }).focus();
  await user.keyboard("c");
  expect(await screen.findByTestId("a.rs:21")).toContainElement(composer());
});

test("going to a chunk by key or in the file list takes the line along", async () => {
  const user = await openCode();
  await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
  expect(seen.selected).toEqual(line("a.rs", 21, "deletions"));
  await user.click(screen.getByRole("button", { name: "Jump to b.rs" }));
  expect(seen.selected).toEqual(line("b.rs", 1, "deletions"));
  await user.click(screen.getByRole("button", { name: "Jump to a.rs" }));
  expect(seen.selected).toEqual(line("a.rs", 1, "deletions"));
});

test("neither Escape nor pressing the line again takes the line away", async () => {
  const user = await openCode();
  await user.keyboard("{ArrowDown}{Shift>}{ArrowUp}{/Shift}{Escape}{Escape}");
  expect(seen.selected).toEqual(line("a.rs", 1, "deletions"));
  act(() => {
    seen.unselect();
  });
  await user.keyboard("{ArrowDown}");
  expect(seen.selected).toEqual(line("a.rs", 1));
});

test("the line stays when a revision and a story arrive", async () => {
  const daemon = new Daemon(FILES);
  const user = await openCode(daemon);
  await user.keyboard("{ArrowDown>4/}");
  expect(seen.selected).toEqual(line("a.rs", 21));

  daemon.move({ "a.rs": ["zero", "one", "two"], "b.rs": ["three"] });
  await waitFor(() => {
    expect(seen.selected).toEqual(line("a.rs", 41));
  });
  expect(position()).toBe("Hunk 3 of 4 · 0 reviewed");
  daemon.tell({ Spinning: [3, 0, 1, 2] });
  daemon.push("updated");
  await screen.findByRole("radio", { name: "File order" });
  expect(seen.selected).toEqual(line("a.rs", 41));
  expect(diff()).toHaveFocus();

  // Its chunk is gone: the one that follows takes the reader.
  daemon.move({ "b.rs": ["three"] });
  await waitFor(() => {
    expect(seen.selected).toEqual(line("b.rs", 1, "deletions"));
  });
});

test("after a finding is dismissed the arrows go on, from its line when it was gone to", async () => {
  const daemon = new Daemon(FILES);
  daemon.findings = [finding("one", { kind: "in_place", line: 21 })];
  open(daemon);
  const user = userEvent.setup();
  await user.click(await screen.findByRole("button", { name: "a.rs L21" }));
  const card = within(
    await screen.findByRole("article", { name: "Finding: Title one" })
  );
  expect(seen.selected).toEqual(line("a.rs", 21));

  await user.click(card.getByRole("button", { name: "Dismiss" }));
  await user.keyboard("Never null{Enter}");
  await waitFor(() => {
    expect(diff()).toHaveFocus();
  });
  await user.keyboard("{ArrowDown}");
  expect(seen.selected).toEqual(line("b.rs", 1, "deletions"));
});

test("after a comment opened from the list closes, the arrows go on from its line", async () => {
  const daemon = new Daemon(FILES);
  daemon.outside.open();
  daemon.outside.threads = [comment("t1", "Why retry?")];
  const user = await openCode(daemon);
  await user.keyboard("{Alt>}{Shift>}{ArrowDown}{/Shift}{/Alt}");
  await user.click(
    await screen.findByRole("button", { name: "1 open comment" })
  );
  await user.click(await screen.findByRole("button", { name: /Why retry/ }));
  expect(seen.selected).toEqual(line("a.rs", 1));
  await user.click(await screen.findByRole("button", { name: "Close thread" }));
  expect(screen.queryByRole("button", { name: "Close thread" })).toBeNull();
});

test("another visit starts at the top again", async () => {
  const user = await openCode();
  await user.keyboard("{ArrowDown>4/}");
  cleanUp();
  expect(changesCursor(cursorKey("r1"))).toBeNull();
  open(new Daemon(FILES));
  await showChanges();
  await waitFor(() => {
    expect(seen.selected).toEqual(line("a.rs", 1, "deletions"));
  });
});
