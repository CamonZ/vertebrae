import { required } from "../../test/required";
import { useUIStore } from "../../stores/uiStore";
import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { commands as commandBindings, type WorktreeChanges as Changes } from "../../bindings";
import { addPr, chatSession, fakeGithub, installFakeGithub, linkedPr, prLink, pullRequest, resetFakeGithub, seedChats } from "../../test/fakeGithub";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { WorktreeChanges } from "./WorktreeChanges";
import { useWorktreeWatch } from "./workspace/useWorktreeWatch";

const commands = vi.mocked(commandBindings);
vi.mock("./workspace/useWorktreeWatch", () => ({ useWorktreeWatch: vi.fn(() => null) }));
vi.mock("../../bindings", () => ({
  commands: {
    loadWorktreeChanges: vi.fn(), listComparisonChoices: vi.fn(), listWorktreeDirectory: vi.fn(),
    worktreeFileExists: vi.fn(), resolveWorktreeGithub: vi.fn(), pollGithubPrs: vi.fn(),
    listGithubOpenPrs: vi.fn(), getGithubPr: vi.fn(), rerunGithubPrCheck: vi.fn(),
    cancelGithubPrCheck: vi.fn(), getWorktreePublishedHead: vi.fn(),
  },
}));

const changesAt = (head: string): Changes => ({
  base_branch: "refs/heads/main", base_unavailable: null,
  comparison: { base_commit: "base-sha", selected_base_commit: "base-sha", target_commit: head, working_tree: true, merge_base: true },
  totals: { additions: 0, deletions: 0, binary_files: 0 }, files: [],
});

const watcherReload = () => { const calls = vi.mocked(useWorktreeWatch).mock.calls; act(() => { required(calls[calls.length - 1])[1](); }); };

describe("WorktreeChanges PR association", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    commands.listComparisonChoices.mockResolvedValue({ status: "ok", data: [] });
    commands.listWorktreeDirectory.mockResolvedValue({ status: "ok", data: { path: "", truncated: false, entries: [] } });
    const world = fakeGithub(), pr = pullRequest(482, { headRef: "feature/a" });
    addPr(world, pr); installFakeGithub(commands, world);
    seedChats(chatSession("chat", "/wt", "feature/a", { link: prLink("/wt", "feature/a", linkedPr(pr)) }));
  });
  afterEach(() => { resetFakeGithub(); useUIStore.getState().forget(); });

  it("resolves pinned branch once across reloads/commits and exposes PR palette actions", async () => {
    commands.loadWorktreeChanges.mockResolvedValue({ status: "ok", data: changesAt("sha-a") });
    useUIStore.getState().saveChanges("chat", "/wt", { source: "worktree" });
    render(<WorktreeChanges sessionId="chat" worktreePath="/wt" prBranch="feature/a" />);
    expect(await screen.findByRole("button", { name: "Open PR #482 on GitHub" })).toBeInTheDocument();
    expect(commands.resolveWorktreeGithub.mock.calls).toEqual([["/wt", "feature/a"]]);

    watcherReload(); await waitFor(() => { expect(commands.loadWorktreeChanges.mock.calls).toHaveLength(2); });
    commands.loadWorktreeChanges.mockResolvedValue({ status: "ok", data: changesAt("sha-b") });
    watcherReload(); await waitFor(() => { expect(commands.loadWorktreeChanges.mock.calls).toHaveLength(3); });
    expect(commands.resolveWorktreeGithub.mock.calls).toHaveLength(1);

    const toggle = await screen.findByTestId("pr-checks-toggle");
    const prEntries = () => {
      const { contexts, initial } = focusedPaletteScopes(toggle);
      act(() => { useUIStore.getState().openPalette(initial, contexts); });
      const { overlay } = useUIStore.getState();
      const items = (overlay.kind === "command_palette" ? overlay.contexts : []).find((s) => s.id === "changes")?.items.filter((i) => i.id.startsWith("changes-pr-")) ?? [];
      act(() => { useUIStore.getState().closePalette(); });
      return items;
    };
    const items = prEntries();
    expect(items.map((i) => [i.label, i.hint])).toEqual([
      ["Show PR checks", "#482"], ["Refresh PR", "#482"], ["Open PR on GitHub", "#482"], ["Unlink PR (local only)", "#482"],
    ]);
    await act(async () => { await required(items[0]).run(); });
    expect(screen.getByTestId("pr-checks-drawer")).toBeInTheDocument();
    expect(required(prEntries()[0]).label).toBe("Hide PR checks");
  });

  it("shows no PR bar and resolves nothing without a pinned branch", async () => {
    commands.loadWorktreeChanges.mockResolvedValue({ status: "ok", data: changesAt("sha-a") });
    render(<WorktreeChanges sessionId="chat" worktreePath="/wt" />);
    await waitFor(() => { expect(commands.loadWorktreeChanges.mock.calls).toHaveLength(1); });
    await act(async () => { await Promise.resolve(); });
    expect(screen.queryByTestId("pr-association-bar")).not.toBeInTheDocument();
    expect(commands.resolveWorktreeGithub.mock.calls).toHaveLength(0);
  });
});
