import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { beforeEach, expect, it, vi } from "vitest";
import { queryClient } from "../../query/queryClient";
import { FileReferenceNavigationContext } from "./FileReferenceNavigationContext";
import { findFileCheckout } from "./findFileCheckout";
import { MarkdownContent } from "./MarkdownContent";
import { recheckFileLinks } from "./MarkdownFileLink";

type Entry = "file" | "directory" | "unreadable" | "missing";
const disk = vi.hoisted(() => new Map<string, Entry>());
vi.mock("../../bindings", () => {
  const failed = { status: "error", error: { message: "Unreadable" } };
  const entry = (root: string, path: string) => disk.get(`${root}/${path}`) ?? "missing";
  return {
    commands: {
      worktreeFileExists: vi.fn((root: string, path: string) =>
        Promise.resolve(entry(root, path) === "unreadable" ? failed : { status: "ok", data: entry(root, path) === "file" })
      ),
      readWorktreeFile: vi.fn((root: string, path: string) =>
        Promise.resolve(entry(root, path) === "missing" ? { status: "ok", data: { kind: "missing" } } : failed)
      ),
    },
  };
});

const CHECKOUTS = ["/wt", "/repo"];
const open = vi.fn();

function Message({ text, checkouts = CHECKOUTS }: { text: string; checkouts?: string[] }) {
  return (
    <FileReferenceNavigationContext.Provider value={{ checkouts, open }}>
      <MarkdownContent text={text} />
    </FileReferenceNavigationContext.Provider>
  );
}
const links = () => screen.queryAllByTestId("local-file-reference-link");

beforeEach(() => {
  cleanup();
  queryClient.clear();
  disk.clear();
  open.mockReset();
});

it("links only explicit destinations that are files, and keeps other kinds of links", async () => {
  for (const path of ["src/a.ts", "v1.2.3", "user.name"]) disk.set(`/wt/${path}`, "file");
  disk.set("/wt/src", "directory");
  disk.set("/wt/.git/config", "unreadable");
  render(
    <Message
      text={[
        "[parses `input`](src/a.ts:12:4) `src/a.ts` `user.name` `v1.2.3` `.map` src/a.ts",
        "[gone](src/gone.ts) [folder](src) [secret](.git/config) [outside](../a.ts) [foreign](/etc/passwd)",
        "[script](javascript:alert) [site](https://example.com) [ticket](vtb://ticket/fdf310ee-2189-4ca5-adeb-26b93bc918c2)",
      ].join("\n\n")}
    />
  );

  const link = await screen.findByRole("button", { name: "parses input" });
  await waitFor(() => { expect(queryClient.isFetching()).toBe(0); });
  expect(links()).toEqual([link]);
  expect(link).toHaveAttribute("title", "Open src/a.ts:12:4");
  for (const label of ["gone", "folder", "secret", "outside", "foreign", "script"]) {
    expect(screen.getByText(label)).not.toHaveAttribute("class");
  }
  expect(screen.getByTestId("external-url-link")).toHaveTextContent("site");
  expect(screen.getByTestId("vtb-entity-link")).toHaveTextContent("ticket");

  fireEvent.click(link);
  expect(open).toHaveBeenCalledExactlyOnceWith({ root: null, path: "src/a.ts", line: 12, column: 4 });
});

it("links nothing outside a chat", () => {
  disk.set("/wt/a.ts", "file");
  render(<MarkdownContent text="[a](a.ts)" />);
  expect(links()).toEqual([]);
});

it("follows files that appear, go away, or belong to another checkout", async () => {
  const view = render(<Message text="[a](a.ts)" />);
  await waitFor(() => { expect(queryClient.isFetching()).toBe(0); });
  expect(links()).toEqual([]);

  disk.set("/repo/a.ts", "file");
  act(() => { recheckFileLinks(CHECKOUTS); });
  expect(await screen.findByRole("button", { name: "a" })).toHaveAttribute("title", "Open a.ts in the main checkout");

  disk.clear();
  act(() => { recheckFileLinks(CHECKOUTS); });
  await waitFor(() => { expect(links()).toEqual([]); });

  disk.set("/other/a.ts", "file");
  view.rerender(<Message text="[a](a.ts)" checkouts={["/other", "/repo"]} />);
  expect(await screen.findByRole("button", { name: "a" })).toHaveAttribute("title", "Open a.ts");
});

it("lets the main checkout answer only for a path that the worktree does not have", async () => {
  await hegel.testAsync(async (tc) => {
    const entries = gs.sampledFrom<Entry>(["file", "directory", "unreadable", "missing"]);
    const [worktree, main] = [tc.draw(entries), tc.draw(entries)];
    disk.set("/wt/a", worktree);
    disk.set("/repo/a", main);

    const mainAnswer = main === "file" ? "/repo" : null;
    const expected = { file: "/wt", missing: mainAnswer, directory: null, unreadable: null }[worktree];
    expect(await findFileCheckout("a", CHECKOUTS)).toBe(expected);
    expect(await findFileCheckout("a", ["/repo"])).toBe(mainAnswer);
  }, { testCases: 40 });
});
