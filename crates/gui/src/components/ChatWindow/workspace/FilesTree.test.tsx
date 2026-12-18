import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands as commandBindings } from "../../../bindings";
import { FilesTree } from "./FilesTree";

const commands = vi.mocked(commandBindings);
vi.mock("../../../bindings", () => ({ commands: { listWorktreeDirectory: vi.fn() } }));
const list = commands.listWorktreeDirectory;
type ListResult = Awaited<ReturnType<typeof list>>;
const listing = (path: string, names: string[], truncated = false): ListResult => ({
  status: "ok",
  data: { path, truncated, entries: names.map((name) => ({ name, path: path ? `${path}/${name}` : name, kind: name.endsWith("dir") ? "directory" : "file", symlink: name.startsWith("link") })) },
});
const tree = (refreshToken = 0, onOpen = vi.fn()) => (
  <FilesTree worktreePath="/w" statuses={new Map()} activePath={null} refreshToken={refreshToken} onOpen={onOpen} />
);

beforeEach(() => list.mockReset());

describe("FilesTree", () => {
  it("expands symlinked folders and reports truncation", async () => {
    list.mockResolvedValueOnce(listing("", ["linkdir", "a"], true)).mockResolvedValueOnce(listing("linkdir", ["inner.ts"]));
    render(tree());
    expect(await screen.findByText("Only the first 2 entries are shown.")).toBeVisible();
    const link = screen.getByRole("button", { name: /linkdir/ });
    expect(link).toHaveAccessibleName(/^linkdir ?\(symlink\)$/);
    fireEvent.click(link);
    expect(await screen.findByRole("button", { name: "inner.ts" })).toBeVisible();
    expect(list).toHaveBeenLastCalledWith("/w", "linkdir");
  });

  it("refreshes loaded folders in place and drops stale responses", async () => {
    let resolveStale: (v: ListResult) => void = () => {};
    list.mockResolvedValueOnce(listing("", ["dir"])).mockResolvedValueOnce({ status: "error", error: { message: "denied" } });
    const onOpen = vi.fn(), view = render(tree(0, onOpen));
    fireEvent.click(await screen.findByRole("button", { name: "dir" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("denied");
    list.mockReturnValueOnce(new Promise((r) => { resolveStale = r; }))
      .mockResolvedValueOnce(listing("dir", ["fresh.txt"])).mockResolvedValueOnce(listing("", ["dir"])).mockResolvedValueOnce(listing("dir", ["fresh.txt"]));
    view.rerender(tree(1, onOpen)); view.rerender(tree(2, onOpen));
    fireEvent.click(await screen.findByRole("button", { name: "fresh.txt" }));
    expect(onOpen).toHaveBeenCalledWith("dir/fresh.txt");
    expect(screen.getByRole("button", { name: "dir" })).toHaveAttribute("aria-expanded", "true");
    await act(async () => { resolveStale(listing("", ["stale"])); });
    expect(screen.queryByRole("button", { name: "stale" })).toBeNull();
    expect(list).toHaveBeenCalledTimes(6);
  });
});
