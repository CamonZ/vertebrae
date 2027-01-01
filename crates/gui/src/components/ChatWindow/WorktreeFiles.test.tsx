import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { commands as bindings, FileBody } from "../../bindings";
import { required } from "../../test/required";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { SelectionDiscussionActionsContext, type DiscussionActions } from "./selectionDiscussionState";
import type { DocumentEditorProps } from "./workspace/DocumentEditor";
import { useDocumentStore } from "./workspace/documentStore";
import type { WorkingSource } from "./workspace/sourceRoute";
import { WorktreeFiles } from "./WorktreeFiles";

const commands = vi.hoisted(() => ({
  loadWorktreeChanges: vi.fn<typeof bindings.loadWorktreeChanges>(),
  listWorktreeDirectory: vi.fn<typeof bindings.listWorktreeDirectory>(),
  readWorktreeFile: vi.fn<typeof bindings.readWorktreeFile>(),
  saveWorktreeFile: vi.fn<typeof bindings.saveWorktreeFile>(),
  openLocalFile: vi.fn().mockResolvedValue({ status: "ok", data: null }),
  worktreeFileExists: vi.fn().mockResolvedValue({ status: "ok", data: true }),
}));
const watch = vi.hoisted(() => ({ changed: () => {}, error: null as string | null }));

vi.mock("./workspace/useWorktreeWatch", () => ({
  useWorktreeWatch: (_path: string, changed: () => void) => { watch.changed = changed; return watch.error; },
}));
vi.mock("../../bindings", () => ({ commands }));
vi.mock("./workspace/DocumentEditor", () => ({
  default: ({ path, contents, reveal, onChange }: DocumentEditorProps) => (
    <textarea
      aria-label={`Edit ${path}`} data-reveal={reveal ? `${String(reveal.line)}-${String(reveal.endLine)}` : undefined}
      defaultValue={contents ?? ""} onChange={(e) => { onChange(e.target.value); }}
    />
  ),
}));

function Files({ source = null, onShowOwnWorktree }: { source?: WorkingSource | null; onShowOwnWorktree?: () => void }) {
  return <WorktreeFiles worktreePath="/w" source={source} onShowOwnWorktree={onShowOwnWorktree} />;
}

const text = (contents: string, revision: string): FileBody => ({ kind: "text", contents, revision });
let disk: Record<string, FileBody> = {};

beforeEach(() => {
  vi.clearAllMocks();
  watch.error = null;
  useDocumentStore.setState({ workspaces: {} });
  disk = { "app.ts": text("one\ntwo\n", "r1"), "same.ts": text("same\n", "r1") };
  const totals = { additions: 1, deletions: 0, binary_files: 0 };
  commands.loadWorktreeChanges.mockResolvedValue({
    status: "ok",
    data: {
      base_branch: "refs/heads/main", base_unavailable: null, totals,
      comparison: { base_commit: "b", selected_base_commit: "b", target_commit: "h", working_tree: true, merge_base: true },
      files: [{ path: "app.ts", old_path: null, status: "modified", marker: null, totals, patch: "" }],
    },
  });
  commands.listWorktreeDirectory.mockResolvedValue({
    status: "ok",
    data: { path: "", truncated: false, entries: Object.keys(disk).map((path) => ({ name: path, path, kind: "file" as const, symlink: false })) },
  });
  commands.readWorktreeFile.mockImplementation((_, path) => Promise.resolve({ status: "ok", data: disk[path] ?? { kind: "missing" } }));
  commands.saveWorktreeFile.mockImplementation((_, path, contents) => {
    disk[path] = text(contents, `saved:${contents}`);
    return Promise.resolve({ status: "ok", data: { kind: "saved", revision: `saved:${contents}` } });
  });
});

const editor = (path = "app.ts") => screen.findByRole("textbox", { name: `Edit ${path}` });
const treeFile = (path: string) => screen.findByRole("button", { name: new RegExp(`^${path}`) });
async function edit(value: string) {
  fireEvent.click(await treeFile("app.ts"));
  const box = await editor();
  fireEvent.change(box, { target: { value } });
  return box;
}

describe("WorktreeFiles", () => {
  it("opens files from the tree, whole, without anything of a comparison", async () => {
    render(<Files />);
    expect(screen.getByText("No file open.")).toBeInTheDocument();
    fireEvent.click(await treeFile("same.ts"));
    expect(await editor("same.ts")).toHaveValue("same\n");
    fireEvent.click(await treeFile("app.ts"));
    expect(await editor()).toHaveValue("one\ntwo\n");

    const tabs = screen.getByRole("navigation", { name: "Open documents" });
    expect(within(tabs).getAllByRole("button", { name: /^(?!Close)/ }).map((tab) => tab.textContent)).toEqual(["same.ts", "app.ts"]);
    expect(screen.queryByText(/compar|baseline|viewed|\bdiff\b/i)).toBeNull();
  });

  it("opens a reference at its lines, beside a folded tree", async () => {
    const view = render(<Files source={{ path: "app.ts", line: 1, endLine: 2, nonce: 1 }} />);
    expect(await editor()).toHaveAttribute("data-reveal", "1-2");
    expect(screen.getByRole("button", { name: "Show files" })).toHaveAttribute("aria-expanded", "false");
    view.rerender(<Files source={{ path: "same.ts", nonce: 2 }} />);
    expect(await editor("same.ts")).not.toHaveAttribute("data-reveal");
  });

  it("reads an open file again for a reference, and keeps unsaved edits", async () => {
    const source = { path: "app.ts", line: 1, column: 7 };
    const view = render(<Files source={{ ...source, nonce: 1 }} />);
    await editor();
    disk["app.ts"] = text("rewritten\n", "r2");
    view.rerender(<Files source={{ ...source, nonce: 2 }} />);
    await waitFor(() => { expect(screen.getByRole("textbox")).toHaveValue("rewritten\n"); });
    fireEvent.click(screen.getByRole("button", { name: "Open in external editor" }));
    await waitFor(() => { expect(commands.openLocalFile).toHaveBeenCalledWith({ projectRoot: "/w", path: "app.ts", line: 1, column: 7, editor: null }); });

    fireEvent.change(await editor(), { target: { value: "mine\n" } });
    disk["app.ts"] = text("theirs\n", "r3");
    view.rerender(<Files source={{ ...source, nonce: 3 }} />);
    expect(await editor()).toHaveValue("mine\n");
    expect(screen.getByText("Unsaved")).toBeInTheDocument();
  });

  it("says when the files are not the chat's own, and leads back", () => {
    const back = vi.fn();
    const view = render(<Files />);
    expect(screen.queryByText(/main checkout/)).toBeNull();
    view.rerender(<Files onShowOwnWorktree={back} />);
    expect(screen.getByText(/project’s main checkout/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Show this chat’s worktree" }));
    expect(back).toHaveBeenCalledOnce();
  });

  it("saves with Cmd+S against the revision read, and overwrites a conflict only when asked", async () => {
    render(<Files />);
    const box = await edit("saved\n");
    fireEvent.keyDown(box, { key: "s", metaKey: true });
    await waitFor(() => { expect(commands.saveWorktreeFile).toHaveBeenCalledExactlyOnceWith("/w", "app.ts", "saved\n", "r1"); });

    fireEvent.change(box, { target: { value: "mine\n" } });
    commands.saveWorktreeFile.mockResolvedValueOnce({ status: "ok", data: { kind: "conflict", current: "agent" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("changed on disk");
    fireEvent.click(within(alert).getByRole("button", { name: "Overwrite with my edits" }));
    await waitFor(() => { expect(commands.saveWorktreeFile).toHaveBeenLastCalledWith("/w", "app.ts", "mine\n", "agent"); });
    await waitFor(() => { expect(screen.queryByRole("alert")).toBeNull(); });
  });

  it("asks before closing a file with unsaved edits, and keeps them on Cancel", async () => {
    render(<Files />);
    await edit("draft\n");
    const close = async (answer: string) => {
      fireEvent.click(screen.getByRole("button", { name: "Close app.ts" }));
      fireEvent.click(within(await screen.findByRole("dialog", { name: "Unsaved changes" })).getByRole("button", { name: answer }));
    };
    await close("Cancel");
    expect(await editor()).toHaveValue("draft\n");
    await close("Discard");
    await waitFor(() => { expect(screen.queryByRole("textbox")).toBeNull(); });
    expect(commands.saveWorktreeFile).not.toHaveBeenCalled();

    await edit("kept\n");
    await close("Save");
    await waitFor(() => { expect(commands.saveWorktreeFile).toHaveBeenCalledWith("/w", "app.ts", "kept\n", "r1"); });
    await waitFor(() => { expect(screen.queryByRole("textbox")).toBeNull(); });
  });

  it("reads the marks and places file discussions again when the checkout changes", async () => {
    const filesChanged = vi.fn();
    render(
      <SelectionDiscussionActionsContext.Provider value={{ filesChanged } as unknown as DiscussionActions}>
        <Files />
      </SelectionDiscussionActionsContext.Provider>
    );
    await treeFile("app.ts");
    await waitFor(() => { expect(commands.loadWorktreeChanges).toHaveBeenCalledTimes(1); });
    const before = filesChanged.mock.calls.length;
    watch.changed();
    await waitFor(() => { expect(commands.loadWorktreeChanges).toHaveBeenCalledTimes(2); });
    expect(filesChanged.mock.calls.length).toBeGreaterThan(before);

    const refresh = required(focusedPaletteScopes(screen.getByRole("region", { name: "Files" })).contexts.find((s) => s.id === "files")).items.find((i) => i.label === "Refresh files");
    void required(refresh).run();
    await waitFor(() => { expect(commands.loadWorktreeChanges).toHaveBeenCalledTimes(3); });
  });

  it("works outside Git, and says when the checkout cannot be watched", async () => {
    commands.loadWorktreeChanges.mockResolvedValue({ status: "error", error: { message: "Not a git repository" } });
    watch.error = "Too many open files";
    render(<Files />);
    expect(screen.getByRole("alert")).toHaveTextContent("Files are not updating by themselves: Too many open files");
    fireEvent.click(await treeFile("app.ts"));
    expect(await editor()).toHaveValue("one\ntwo\n");
  });
});
