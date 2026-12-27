import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WorktreeChanges } from "./WorktreeChanges";
import { commands as commandBindings, type FileBody, type WorktreeChanges as Changes } from "../../bindings";
import { useDocumentStore } from "./workspace/documentStore";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import type { AllChangesViewProps } from "./workspace/AllChangesView";
import type { DocumentEditorProps } from "./workspace/DocumentEditor";

const commands = vi.mocked(commandBindings);

vi.mock("./workspace/useWorktreeWatch", () => ({ useWorktreeWatch: vi.fn(() => null) }));

vi.mock("../../bindings", () => ({
  commands: {
    loadWorktreeChanges: vi.fn(),
    loadChangeSides: vi.fn(),
    openLocalFile: vi.fn().mockResolvedValue({ status: "ok", data: null }),
    listComparisonChoices: vi.fn().mockResolvedValue({ status: "ok", data: [] }),
    listWorktreeDirectory: vi.fn(),
    worktreeFileExists: vi.fn().mockResolvedValue({ status: "ok", data: true }),
    readWorktreeFile: vi.fn(),
    readWorktreeBaselineFile: vi.fn(),
    saveWorktreeFile: vi.fn(),
  },
}));

vi.mock("./workspace/AllChangesView", () => ({
  default: function AllDiffs({ files, onOpen }: AllChangesViewProps) {
    return (
      <div data-testid="all-diffs">
        {files.map((file) => (
          <section key={file.path} aria-label={`Diff for ${file.path}`}>
            <button type="button" onClick={() => { onOpen?.(file.path); }}>Open diff {file.path}</button>
          </section>
        ))}
      </div>
    );
  },
}));

vi.mock("./workspace/DocumentEditor", () => ({
  default: ({ path, contents, onChange }: DocumentEditorProps) => (
    <div data-testid="document-editor">
      {contents != null && (
        <textarea aria-label={`Edit ${path}`} defaultValue={contents} onChange={(e) => { onChange(e.target.value); }} />
      )}
    </div>
  ),
}));

const text = (contents: string, revision: string): FileBody => ({ kind: "text", contents, revision });

const empty: Changes = {
  base_branch: "refs/heads/main",
  base_unavailable: null,
  comparison: { base_commit: "base-sha", selected_base_commit: "base-sha", target_commit: "head-sha", working_tree: true, merge_base: true },
  totals: { additions: 0, deletions: 0, binary_files: 0 },
  files: [],
};

const modified: Changes = {
  ...empty,
  totals: { additions: 2, deletions: 1, binary_files: 0 },
  files: [
    { path: "src/app.ts", old_path: null, status: "modified", marker: null, totals: { additions: 2, deletions: 0, binary_files: 0 }, patch: "@@ -1 +1 @@\n-old\n+new\n" },
    { path: "gone.txt", old_path: null, status: "deleted", marker: null, totals: { additions: 0, deletions: 1, binary_files: 0 }, patch: "@@ -1 +0,0 @@\n-bye\n" },
  ],
};

let disk: Record<string, FileBody> = {};

beforeEach(() => {
  localStorage.clear();
  useDocumentStore.setState({ workspaces: {} });
  useUIStore.getState().closePalette();
  disk = { "src/app.ts": text("unchanged\nnew\n", "r1") };

  commands.loadWorktreeChanges.mockReset().mockResolvedValue({ status: "ok", data: empty });
  commands.listComparisonChoices.mockReset().mockResolvedValue({ status: "ok", data: [] });
  commands.listWorktreeDirectory.mockReset().mockResolvedValue({ status: "ok", data: { path: "", entries: [], truncated: false } });
  commands.readWorktreeFile.mockReset().mockImplementation((_, path) =>
    Promise.resolve({ status: "ok", data: disk[path] ?? { kind: "missing" } })
  );
  commands.readWorktreeBaselineFile.mockReset().mockResolvedValue({ status: "ok", data: text("unchanged\nold\n", "b1") });
  commands.saveWorktreeFile.mockReset().mockImplementation((_, path, contents) => {
    disk[path] = text(contents, `saved:${contents}`);
    return Promise.resolve({ status: "ok", data: { kind: "saved", revision: `saved:${contents}` } });
  });
});

afterEach(() => { vi.useRealTimers(); });

async function runChangesCommand(from: HTMLElement, label: string) {
  const { contexts } = focusedPaletteScopes(from);
  const item = contexts.find((s) => s.id === "changes")?.items.find((e) => e.label === label);
  await act(async () => {
    await required(item).run();
    await new Promise((r) => requestAnimationFrame(r));
  });
}

async function openChangedFile() {
  commands.loadWorktreeChanges.mockResolvedValue({ status: "ok", data: modified });
  render(<WorktreeChanges sessionId="chat" worktreePath="/worktree" />);
  fireEvent.click(await screen.findByRole("button", { name: "Open diff src/app.ts" }));
  await screen.findByRole("textbox", { name: "Edit src/app.ts" });
}

describe("WorktreeChanges", () => {
  it("defaults to whole branch, refreshes via palette, and switches to Uncommitted", async () => {
    render(<WorktreeChanges sessionId="chat" worktreePath="/worktree" />);
    await screen.findByText("No changes against this baseline.");
    expect(commands.loadWorktreeChanges).toHaveBeenCalledExactlyOnceWith("/worktree", {
      base: null, target: { kind: "working_tree" }, merge_base: true,
    });

    const changes = screen.getByRole("region", { name: "Worktree changes" });
    changes.focus();
    await runChangesCommand(changes, "Refresh changes");
    await waitFor(() => { expect(commands.loadWorktreeChanges).toHaveBeenCalledTimes(2); });

    fireEvent.click(screen.getByLabelText("Comparison base"));
    fireEvent.click(required(screen.getAllByRole("option").find((o) => o.getAttribute("data-value") === "head")));
    await waitFor(() => {
      expect(commands.loadWorktreeChanges).toHaveBeenLastCalledWith("/worktree", {
        base: { kind: "head" }, target: { kind: "working_tree" }, merge_base: false,
      });
    });
  });

  it("navigates the changed-file list with arrow keys and toggles viewed with v", async () => {
    commands.loadWorktreeChanges.mockResolvedValue({ status: "ok", data: modified });
    render(<WorktreeChanges sessionId="chat" worktreePath="/worktree" />);
    const first = await screen.findByRole("button", { name: "Jump to src/app.ts" });
    const last = screen.getByRole("button", { name: "Jump to gone.txt" });
    const changes = screen.getByRole("region", { name: "Worktree changes" });
    changes.focus();
    await runChangesCommand(changes, "Show file list");
    expect(first).toHaveFocus();

    fireEvent.keyDown(first, { key: "ArrowDown" });
    expect(last).toHaveFocus();
    fireEvent.keyDown(last, { key: "ArrowUp" });
    expect(first).toHaveFocus();

    fireEvent.keyDown(changes, { key: "v" });
    expect(screen.getByLabelText("Comparison totals")).toHaveTextContent(/1\s*\/\s*2\s*viewed/);
  });

  it("saves with Cmd+S against read revision and reconciles on save conflict", async () => {
    await openChangedFile();
    const editor = screen.getByRole("textbox", { name: "Edit src/app.ts" });
    fireEvent.change(editor, { target: { value: "saved\n" } });
    fireEvent.keyDown(editor, { key: "s", metaKey: true });
    await waitFor(() => {
      expect(commands.saveWorktreeFile).toHaveBeenCalledExactlyOnceWith("/worktree", "src/app.ts", "saved\n", "r1");
    });

    fireEvent.change(editor, { target: { value: "mine\n" } });
    commands.saveWorktreeFile.mockResolvedValueOnce({ status: "ok", data: { kind: "conflict", current: "agent" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("changed on disk");

    fireEvent.click(within(alert).getByRole("button", { name: "Overwrite with my edits" }));
    await waitFor(() => {
      expect(commands.saveWorktreeFile).toHaveBeenLastCalledWith("/worktree", "src/app.ts", "mine\n", "agent");
    });
    await waitFor(() => { expect(screen.queryByRole("alert")).toBeNull(); });
  });

  it("asks to save, discard or cancel when closing a dirty document", async () => {
    await openChangedFile();
    fireEvent.change(screen.getByRole("textbox", { name: "Edit src/app.ts" }), { target: { value: "draft\n" } });

    fireEvent.click(screen.getByRole("button", { name: "Close src/app.ts" }));
    const dialog = await screen.findByRole("dialog", { name: "Unsaved changes" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(screen.getByRole("textbox", { name: "Edit src/app.ts" })).toHaveValue("draft\n");

    fireEvent.click(screen.getByRole("button", { name: "Close src/app.ts" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Unsaved changes" })).getByRole("button", { name: "Save" }));
    await waitFor(() => {
      expect(commands.saveWorktreeFile).toHaveBeenCalledWith("/worktree", "src/app.ts", "draft\n", "r1");
    });
  });
});
