import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, expect, test, vi } from "vitest";
import { WorktreeChanges } from "./WorktreeChanges";
import {
  commands as commandBindings,
  type WorktreeChange,
  type WorktreeChanges as Changes,
} from "../../bindings";
import type { AllChangesViewProps } from "./workspace/AllChangesView";
import { useDocumentStore } from "./workspace/documentStore";
import { useReviewedStore } from "./workspace/hunkWalk/reviewedSteps";

const commands = vi.mocked(commandBindings);

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn(), Channel: class {} }));
vi.mock("../settings/vertebraeModel/useVertebraeModel", () => ({
  useVertebraeModel: () => ({ snapshot: null }),
}));
vi.mock("./workspace/useWorktreeWatch", () => ({
  useWorktreeWatch: vi.fn(() => null),
}));
vi.mock("../../bindings", () => ({
  commands: {
    startComparisonScoring: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    loadWorktreeChanges: vi.fn(),
    walkPieces: vi.fn(),
    listComparisonChoices: vi.fn().mockResolvedValue({ status: "ok", data: [] }),
    listWorktreeDirectory: vi.fn().mockResolvedValue({ status: "ok", data: { path: "", entries: [], truncated: false } }),
    worktreeFileExists: vi.fn().mockResolvedValue({ status: "ok", data: true }),
  },
}));

vi.mock("./workspace/AllChangesView", () => ({
  default: ({ files, jumpTarget, lineFocus }: AllChangesViewProps) => (
    <div data-testid="all-diffs">
      <div role="group" aria-label="Code diff selection" tabIndex={0} data-diff-cursor-host="" />
      {files.map((f) => <pre key={f.path} aria-label={`Diff for ${f.path}`}>{f.patch}</pre>)}
      <output aria-label="Jump target">
        {jumpTarget ? `${jumpTarget.path}:${String(jumpTarget.line ?? "")}:${jumpTarget.side ?? ""}` : ""}
      </output>
      <output aria-label="Focused lines">
        {lineFocus ? `${lineFocus.path} ${lineFocus.lines.map((l) => `${l.side}:${String(l.start)}-${String(l.end)}`).join(" ")}` : ""}
      </output>
    </div>
  ),
}));

function change(path: string, status: WorktreeChange["status"], body: string[]): WorktreeChange {
  const added = status === "added";
  const deleted = status === "deleted";
  return {
    path, old_path: null, status, marker: null,
    totals: {
      additions: body.filter((l) => l.startsWith("+")).length,
      deletions: body.filter((l) => l.startsWith("-")).length,
      binary_files: 0,
    },
    patch: [
      `diff --git a/${path} b/${path}`,
      `--- ${added ? "/dev/null" : `a/${path}`}`,
      `+++ ${deleted ? "/dev/null" : `b/${path}`}`,
      ...body, "",
    ].join("\n"),
  };
}

const NEW_LINES = Array.from({ length: 12 }, (_, i) => `+const n${String(i + 1)} = ${String(i)};`);
const changes: Changes = {
  base_branch: "refs/heads/main",
  base_unavailable: null,
  comparison: { base_commit: "base-sha", selected_base_commit: "base-sha", target_commit: "head-sha", working_tree: true, merge_base: true },
  totals: { additions: 17, deletions: 5, binary_files: 0 },
  files: [
    change("src/a.ts", "modified", [
      "@@ -1,2 +1,2 @@", " one", "-two", "+TWO",
      "@@ -10,2 +10,2 @@", " ten", "-eleven", "+ELEVEN",
    ]),
    change("src/b.ts", "modified", ["@@ -5 +5 @@", "-five", "+FIVE"]),
    change("src/new.ts", "added", ["@@ -0,0 +1,12 @@", ...NEW_LINES]),
    change("gone.txt", "deleted", ["@@ -1 +0,0 @@", "-bye"]),
  ],
};

beforeEach(() => {
  localStorage.clear();
  useUIStore.getState().forget();
  useDocumentStore.setState({ workspaces: {} });
  useReviewedStore.setState({ marks: {}, saved: new Set() });
  commands.loadWorktreeChanges.mockReset().mockResolvedValue({ status: "ok", data: changes });
  commands.walkPieces.mockReset().mockImplementation((files) =>
    Promise.resolve({
      status: "ok",
      data: files.map((f) => (f.path === "src/new.ts" ? [{ start: 1, end: 6 }, { start: 7, end: 12 }] : null)),
    })
  );
});

async function enterWalk() {
  render(<WorktreeChanges sessionId="chat" worktreePath="/worktree" />);
  const reading = await screen.findByRole("radiogroup", { name: "Read changes as" });
  fireEvent.click(within(reading).getByRole("radio", { name: "Hunk walk" }));
  return { reading, walk: await screen.findByRole("region", { name: "Hunk walk" }) };
}

test("steps through hunks with Option+Arrows, marks reviewed with v, and round-trips to Line diff", async () => {
  const { reading, walk } = await enterWalk();
  expect(await within(walk).findByText(/^Hunk \d+ of/)).toHaveTextContent("Hunk 1 of 6 · 0 reviewed");
  expect(screen.getByLabelText("Focused lines")).toHaveTextContent("src/a.ts additions:1-2 deletions:1-2");

  const changesRegion = screen.getByRole("region", { name: "Worktree changes" });
  fireEvent.keyDown(changesRegion, { key: "ArrowDown", altKey: true });
  expect(within(walk).getByText(/^Hunk \d+ of/)).toHaveTextContent("Hunk 2 of 6 · 0 reviewed");
  expect(screen.getByLabelText("Focused lines")).toHaveTextContent("src/a.ts additions:10-11 deletions:10-11");

  fireEvent.keyDown(changesRegion, { key: "v" });
  expect(within(walk).getByText(/^Hunk \d+ of/)).toHaveTextContent("Hunk 3 of 6 · 1 reviewed");

  fireEvent.keyDown(changesRegion, { key: "ArrowUp", altKey: true });
  expect(within(walk).getByText(/^Hunk \d+ of/)).toHaveTextContent("Hunk 2 of 6 · 1 reviewed");

  fireEvent.click(within(reading).getByRole("radio", { name: "Line diff" }));
  expect(screen.getByLabelText("Focused lines")).toHaveTextContent("");
  fireEvent.click(within(reading).getByRole("radio", { name: "Hunk walk" }));
  expect(within(await screen.findByRole("region", { name: "Hunk walk" })).getByText(/^Hunk \d+ of/))
    .toHaveTextContent("Hunk 2 of 6 · 1 reviewed");
});

test("cuts new files once per patch and caches across mode switches", async () => {
  const { reading } = await enterWalk();
  expect(commands.walkPieces).toHaveBeenCalledTimes(1);
  expect(required(commands.walkPieces.mock.calls[0])[0]).toEqual([
    { path: "src/new.ts", patch: required(changes.files.find((f) => f.path === "src/new.ts")).patch },
  ]);

  fireEvent.click(within(reading).getByRole("radio", { name: "Line diff" }));
  fireEvent.click(within(reading).getByRole("radio", { name: "Hunk walk" }));
  await screen.findByRole("region", { name: "Hunk walk" });
  expect(commands.walkPieces).toHaveBeenCalledTimes(1);
});

test("keeps a new file as one step when walkPieces fails", async () => {
  commands.walkPieces.mockResolvedValue({ status: "error", error: { message: "no parser" } });
  const error = vi.spyOn(console, "error").mockImplementation(() => {});
  const { walk } = await enterWalk();
  expect(within(walk).getByText(/^Hunk \d+ of/)).toHaveTextContent("Hunk 1 of 5 · 0 reviewed");
  expect(error).toHaveBeenCalled();
  error.mockRestore();
});
