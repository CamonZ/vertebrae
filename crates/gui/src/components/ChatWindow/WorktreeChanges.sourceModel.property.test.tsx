import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { WorktreeChanges } from "./WorktreeChanges";
import { commands as commandBindings, type FileBody, type WorktreeChanges as Changes } from "../../bindings";
import { useDocumentStore } from "./workspace/documentStore";
import type { AllChangesViewProps, JumpTarget } from "./workspace/AllChangesView";
import type { DocumentEditorProps } from "./workspace/DocumentEditor";
import { filePatch, numbered } from "../thread/toolChange/diffPatchBuilder.test.helpers";

const commands = vi.mocked(commandBindings);
vi.mock("./workspace/useWorktreeWatch", () => ({ useWorktreeWatch: vi.fn(() => null) }));
vi.mock("../../bindings", () => ({
  commands: {
    loadWorktreeChanges: vi.fn(),
    listComparisonChoices: vi.fn().mockResolvedValue({ status: "ok", data: [] }),
    listWorktreeDirectory: vi.fn().mockResolvedValue({ status: "ok", data: { path: "", entries: [], truncated: false } }),
    worktreeFileExists: vi.fn().mockResolvedValue({ status: "ok", data: true }),
    readWorktreeFile: vi.fn(),
    readWorktreeBaselineFile: vi.fn(),
    saveWorktreeFile: vi.fn(),
  },
}));
vi.mock("./workspace/AllChangesView", () => ({
  default: ({ files, jumpTarget }: AllChangesViewProps) => (
    <div data-testid="all-diffs">
      {files.map((f) => <section key={f.path} aria-label={`Diff for ${f.path}`} />)}
      <output aria-label="Jump target" data-nonce={jumpTarget?.nonce ?? ""}>{jumpTarget?.path ?? ""}</output>
    </div>
  ),
}));
vi.mock("./workspace/DocumentEditor", () => ({
  default: ({ path, view, contents, onChange, reveal, onRevealed }: DocumentEditorProps) => (
    <div data-testid="document-editor" data-view={view} data-path={path}
      data-reveal={reveal ? `${String(reveal.line)}-${String(reveal.endLine)}` : ""}
      data-scrolled={reveal?.scrolled ? "true" : "false"}>
      {reveal && !reveal.scrolled && <button type="button" onClick={() => onRevealed?.()}>Finish reveal</button>}
      <textarea aria-label={`Edit ${path}`} defaultValue={contents ?? ""} onChange={(e) => { onChange(e.target.value); }} />
    </div>
  ),
}));

const APP = "src/app.ts", UTIL = "src/util.ts";
const BEFORE = numbered("l", 12);
const AFTER = [...BEFORE.slice(0, 4), "changed", ...BEFORE.slice(5)];
const text = (contents: string, revision: string): FileBody => ({ kind: "text", contents, revision });
const changes = (workingTree: boolean): Changes => ({
  base_branch: "refs/heads/main", base_unavailable: null,
  comparison: { base_commit: "base-sha", selected_base_commit: "base-sha", target_commit: "head-sha", working_tree: workingTree, merge_base: true },
  totals: { additions: 1, deletions: 1, binary_files: 0 },
  files: workingTree ? [{ path: APP, old_path: null, status: "modified", marker: null, totals: { additions: 1, deletions: 1, binary_files: 0 }, patch: filePatch({ path: APP, before: BEFORE, after: AFTER }) }] : [],
});

type Reference = "changed" | "unchanged range" | "unchanged file";
const REFS: Record<Reference, Omit<JumpTarget, "nonce">> = {
  changed: { path: APP, line: 5, endLine: 5 },
  "unchanged range": { path: APP, line: 8, endLine: 9 },
  "unchanged file": { path: UTIL, line: 1, endLine: 2 },
};

interface Model {
  rerender(sourceJump: JumpTarget): void;
  nonce: number; edits: number; historical: boolean; historicalFails: boolean; explorerOpen: boolean;
  view: { kind: "all" } | { kind: "file"; path: string };
  jump: { path: string; nonce: number } | null;
  reveal: { path: string; line: number; endLine: number; scrolled: boolean } | null;
  drafts: Map<string, string>;
  disk: Record<string, FileBody>;
}

const ws = () => useDocumentStore.getState().workspaces["/worktree"];
const editable = (m: Model) => !m.historical && m.view.kind === "file";

function expectModel(m: Model) {
  expect(screen.getByRole("button", { name: m.explorerOpen ? "Hide files" : "Show files" })).toHaveAttribute("aria-expanded", String(m.explorerOpen));
  for (const [p, d] of m.drafts) expect(ws()?.documents[p]?.draft).toBe(d);
  if (m.historical) {
    expect(screen.queryByTestId("document-editor")).toBeNull();
    if (m.historicalFails) expect(screen.getByRole("alert")).toHaveTextContent("no commit");
    else expect(screen.getByRole("status", { name: "No changes" })).toBeVisible();
    return;
  }
  if (m.view.kind === "all") {
    expect(ws()?.active ?? null).toBeNull();
    expect(screen.queryByTestId("document-editor")).toBeNull();
    const jump = screen.getByRole("status", { name: "Jump target" });
    expect(jump).toHaveTextContent(m.jump?.path ?? "");
    expect(jump).toHaveAttribute("data-nonce", String(m.jump?.nonce ?? ""));
    return;
  }
  const { path } = m.view;
  expect(ws()?.active).toBe(path);
  const editor = screen.getByTestId("document-editor");
  expect(editor).toHaveAttribute("data-path", path);
  expect(editor).toHaveAttribute("data-view", "file");
  const rev = m.reveal?.path === path ? m.reveal : null;
  expect(editor).toHaveAttribute("data-reveal", rev ? `${String(rev.line)}-${String(rev.endLine)}` : "");
  expect(editor).toHaveAttribute("data-scrolled", rev?.scrolled ? "true" : "false");
  const draft = m.drafts.get(path);
  if (draft !== undefined) expect(screen.getByRole("textbox", { name: `Edit ${path}` })).toHaveValue(draft);
}

const settle = async (m: Model) => { await act(async () => {}); await waitFor(() => { expectModel(m); }, { timeout: 100 }); };
const openRef = async (m: Model, kind: Reference) => {
  const target = { ...REFS[kind], nonce: ++m.nonce };
  m.rerender(target); m.historical = false; m.explorerOpen = false;
  if (kind === "changed") { m.view = { kind: "all" }; m.jump = { path: target.path, nonce: target.nonce }; m.reveal = null; }
  else { m.view = { kind: "file", path: target.path }; m.jump = null; m.reveal = { path: target.path, line: required(target.line), endLine: required(target.endLine), scrolled: false }; }
  await settle(m);
};
const toggleExplorer = async (m: Model) => { fireEvent.click(screen.getByRole("button", { name: m.explorerOpen ? "Hide files" : "Show files" })); m.explorerOpen = !m.explorerOpen; await settle(m); };
const finishReveal = async (m: Model) => { fireEvent.click(screen.getByRole("button", { name: "Finish reveal" })); required(m.reveal).scrolled = true; await settle(m); };
const editShown = async (m: Model) => {
  const path = (m.view as { path: string }).path; const draft = `draft ${String(++m.edits)}`;
  fireEvent.change(screen.getByRole("textbox", { name: `Edit ${path}` }), { target: { value: draft } });
  m.drafts.set(path, draft); m.reveal = null; await settle(m);
};
const saveShown = async (m: Model) => {
  const path = (m.view as { path: string }).path;
  fireEvent.click(screen.getByRole("button", { name: "Save" })); m.drafts.delete(path);
  await waitFor(() => { expect(ws()?.documents[path]?.draft).toBeNull(); }); await settle(m);
};
const allChanges = async (m: Model) => {
  const btn = screen.queryByRole("button", { name: "All changes" }); if (btn) fireEvent.click(btn);
  if (!m.historical) m.view = { kind: "all" }; m.reveal = null; await settle(m);
};
const showPastCommit = async (m: Model, fails: boolean) => {
  m.historicalFails = fails;
  fireEvent.click(screen.getByRole("combobox", { name: "Comparison target" }));
  fireEvent.click(required(screen.getAllByRole("option").find((o) => o.getAttribute("data-value") === "head")));
  m.historical = true; await settle(m);
};

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    reference: async (tc, m) => openRef(m, tc.draw(gs.sampledFrom<Reference>(["changed", "unchanged range", "unchanged file"]))),
    toggleExplorer: async (_tc, m) => toggleExplorer(m),
    finishReveal: async (tc, m) => { tc.assume(editable(m) && m.view.kind === "file" && m.reveal?.path === m.view.path && !m.reveal.scrolled); await finishReveal(m); },
    edit: async (tc, m) => { tc.assume(editable(m)); await editShown(m); if (tc.draw(gs.booleans())) await saveShown(m); },
    save: async (tc, m) => { tc.assume(editable(m) && m.drafts.has((m.view as { path: string }).path)); await saveShown(m); },
    allChanges: async (_tc, m) => allChanges(m),
    pastCommit: async (tc, m) => { tc.assume(!m.historical); await showPastCommit(m, tc.draw(gs.booleans())); },
  },
};

beforeEach(() => { useDocumentStore.setState({ workspaces: {} }); });

async function scenario(run: (m: Model) => Promise<void>) {
  useDocumentStore.setState({ workspaces: {} });
  const m: Model = {
    rerender: () => {}, nonce: 0, edits: 0, historical: false, historicalFails: false, explorerOpen: true,
    view: { kind: "all" }, jump: null, reveal: null, drafts: new Map(),
    disk: { [APP]: text(AFTER.join("\n") + "\n", "a1"), [UTIL]: text("one\ntwo\nthree\n", "u1") },
  };
  commands.loadWorktreeChanges.mockReset().mockImplementation(async (_p, req) =>
    req.target.kind === "working_tree" ? { status: "ok", data: changes(true) }
      : m.historicalFails ? ({ status: "error", error: { message: "no commit" } } as never) : { status: "ok", data: changes(false) }
  );
  commands.readWorktreeFile.mockReset().mockImplementation(async (_w, p) => ({ status: "ok", data: m.disk[p] ?? { kind: "missing" } }));
  commands.readWorktreeBaselineFile.mockReset().mockResolvedValue({ status: "ok", data: text(BEFORE.join("\n") + "\n", "b1") });
  commands.saveWorktreeFile.mockReset().mockImplementation(async (_w, p, c) => { m.disk[p] = text(c, `saved:${c}`); return { status: "ok", data: { kind: "saved", revision: `saved:${c}` } }; });

  const view = render(<WorktreeChanges sessionId="chat" worktreePath="/worktree" />);
  m.rerender = (sourceJump) => { view.rerender(<WorktreeChanges sessionId="chat" worktreePath="/worktree" sourceJump={sourceJump} />); };
  try { await screen.findByLabelText(`Diff for ${APP}`); await settle(m); await run(m); }
  finally { view.unmount(); useUIStore.getState().forget(); }
}

test.each([true, false])("edit and save after a past comparison (failed: %s)", (failed) =>
  scenario(async (m) => { await toggleExplorer(m); await showPastCommit(m, failed); await openRef(m, "unchanged file"); await finishReveal(m); await editShown(m); await saveShown(m); await allChanges(m); })
);

test("generated reference, explorer, edit and comparison sequences match the navigation model", () =>
  hegel.testAsync((tc) => scenario((m) => hegel.stateful.runAsync(tc, machine, m, { stepCount: 15 })), { testCases: 25 }), 60_000);
