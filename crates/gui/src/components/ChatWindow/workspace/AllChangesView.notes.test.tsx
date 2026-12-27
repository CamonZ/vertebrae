import { act, render, screen, within } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import type { WorktreeChange } from "../../../bindings";
import { preparePatches } from "../../thread/toolChange/preparePatches";
import AllChangesView from "./AllChangesView";

vi.mock("@pierre/diffs/react", async (original) => ({
  ...(await original<typeof import("@pierre/diffs/react")>()),
  CodeView: (await import("./PierreStandIn.fixture")).CodeView,
}));

const file = (path: string): WorktreeChange => ({
  path,
  old_path: null,
  status: "modified",
  marker: null,
  totals: { additions: 1, deletions: 1, binary_files: 0 },
  patch: `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -10,3 +10,3 @@\n a();\n-one();\n+two();\n b();\n`,
});
const files = [file("a.rs"), file("b.rs")];
const patches = preparePatches({ kind: "patch", patches: files.map(({ patch }) => patch), review: true });

it("draws each note under its line, those of one line together, as they are now", async () => {
  const view = (say: string) => (
    <AllChangesView
      files={files}
      parsedPatches={patches}
      jumpTarget={null}
      notes={{
        byPath: new Map([["a.rs", [{ line: 11, id: "one" }, { line: 11, id: "two" }, { line: 12, id: "three" }]]]),
        render: (id) => <p>{say} {id}</p>,
      }}
    />
  );
  const { rerender } = render(view("First"));
  await act(async () => { await Promise.resolve(); });

  const shown = () => within(screen.getByRole("region", { name: "diff a.rs" })).getAllByText(/one|two|three/, { selector: "p" });
  expect(shown().map((note) => note.textContent)).toEqual(["First one", "First two", "First three"]);
  expect(shown()[0]?.parentElement).toBe(shown()[1]?.parentElement);
  expect(shown()[0]?.parentElement).not.toBe(shown()[2]?.parentElement);
  expect(within(screen.getByRole("region", { name: "diff b.rs" })).queryByText(/First/)).toBeNull();

  rerender(view("Then"));
  expect(shown().map((note) => note.textContent)).toEqual(["Then one", "Then two", "Then three"]);
});
