import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands as commandBindings, type FileBody } from "../../../bindings";
import { closeDocument, documentOf, loadDocument, openDocument, overwriteDocument, saveDocument, saveDocuments, setDraft, useDocumentStore } from "./documentStore";

const commands = vi.mocked(commandBindings);
vi.mock("../../../bindings", () => ({ commands: { readWorktreeFile: vi.fn(), saveWorktreeFile: vi.fn() } }));
const read = commands.readWorktreeFile, save = commands.saveWorktreeFile;
type ReadResult = Awaited<ReturnType<typeof read>>;
type SaveResult = Awaited<ReturnType<typeof save>>;
const text = (contents: string, revision: string): ReadResult => ({ status: "ok", data: { kind: "text", contents, revision } satisfies FileBody });
const saved = (revision: string): SaveResult => ({ status: "ok", data: { kind: "saved", revision } });
function deferred() { let resolve: (v: ReadResult) => void = () => {}; return { promise: new Promise<ReadResult>((r) => { resolve = r; }), resolve }; }
async function openText(contents: string, revision: string, path = "f") {
  read.mockResolvedValueOnce(text(contents, revision)); openDocument("/w", path, "file");
  await vi.waitFor(() => { expect(documentOf("/w", path)?.disk).toMatchObject({ revision }); });
}
beforeEach(() => { useDocumentStore.setState({ workspaces: {} }); read.mockReset(); save.mockReset(); });

describe("documentStore", () => {
  it("isolates worktrees and drops stale, closed, and reopened reads", async () => {
    const first = deferred();
    read.mockReturnValueOnce(first.promise).mockResolvedValueOnce(text("b", "rb"));
    openDocument("/a", "same.txt", "file"); openDocument("/b", "same.txt", "file");
    await vi.waitFor(() => { expect(documentOf("/b", "same.txt")?.disk).toMatchObject({ contents: "b", revision: "rb" }); });
    closeDocument("/a", "same.txt"); first.resolve(text("late", "ra")); await first.promise;
    expect(documentOf("/a", "same.txt")).toBeUndefined();

    const closed = deferred();
    read.mockReturnValueOnce(closed.promise).mockResolvedValueOnce(text("cur", "r2"));
    openDocument("/w", "f", "file"); closeDocument("/w", "f"); openDocument("/w", "f", "file");
    await vi.waitFor(() => { expect(documentOf("/w", "f")?.disk).toMatchObject({ revision: "r2" }); });
    closed.resolve(text("stale", "r1")); await closed.promise;
    expect(documentOf("/w", "f")?.disk).toMatchObject({ revision: "r2" });

    const older = deferred();
    read.mockReturnValueOnce(older.promise).mockResolvedValueOnce(text("v3", "r3"));
    const stale = loadDocument("/w", "f"); await loadDocument("/w", "f");
    older.resolve(text("v2", "r2")); await stale;
    expect(documentOf("/w", "f")?.disk).toMatchObject({ revision: "r3" });
  });

  it("saves against read revision, clears draft, and ignores reads started before save", async () => {
    await openText("v1", "r1");
    const older = deferred(); read.mockReturnValueOnce(older.promise);
    const stale = loadDocument("/w", "f"); setDraft("/w", "f", "mine"); save.mockResolvedValueOnce(saved("r2"));
    expect(await saveDocument("/w", "f")).toBe(true);
    expect(save).toHaveBeenCalledWith("/w", "f", "mine", "r1");
    older.resolve(text("v1", "r1")); await stale;
    expect(documentOf("/w", "f")).toMatchObject({ draft: null, disk: { kind: "text", contents: "mine", revision: "r2" } });
  });

  it("handles conflicts, missing overwrite, command errors, and batch save failures", async () => {
    await openText("v1", "r1"); setDraft("/w", "f", "mine");
    save.mockResolvedValueOnce({ status: "ok", data: { kind: "conflict", current: "r9" } });
    expect([await saveDocument("/w", "f"), await saveDocument("/w", "f")]).toEqual([false, false]);
    expect(save).toHaveBeenCalledTimes(1);
    expect(documentOf("/w", "f")).toMatchObject({ draft: "mine", conflict: { revision: "r9" } });
    save.mockResolvedValueOnce(saved("r10"));
    expect(await overwriteDocument("/w", "f")).toBe(true);
    expect(save).toHaveBeenLastCalledWith("/w", "f", "mine", "r9");

    setDraft("/w", "f", "mine2"); save.mockResolvedValueOnce({ status: "ok", data: { kind: "conflict", current: null } });
    expect([await saveDocument("/w", "f"), await overwriteDocument("/w", "f")]).toEqual([false, false]);

    await openText("a", "ra", "a"); await openText("b", "rb", "b"); setDraft("/w", "a", "a2"); setDraft("/w", "b", "b2");
    save.mockImplementation(async (_w, p) => (p === "a" ? saved("ra2") : { status: "error", error: { message: "denied" } }));
    expect(await saveDocuments("/w", ["a", "b"])).toEqual(["b"]);
    expect(documentOf("/w", "b")).toMatchObject({ draft: "b2", saveError: "denied" });
  });
});
