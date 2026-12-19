import { required } from "../../../test/required";
import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { commands as commandBindings, type WorktreeChanges } from "../../../bindings";
import type { ChangesQuery } from "./changesQuery";
import {
  useWorktreeChangesLoad,
  type ChangesRefresh,
} from "./useWorktreeChangesLoad";

const commands = vi.mocked(commandBindings);

vi.mock("../../../bindings", () => ({
  commands: { loadWorktreeChanges: vi.fn(), loadPrChanges: vi.fn() },
}));

afterEach(() => {
  vi.clearAllMocks();
});

const QUERY: ChangesQuery = {
  kind: "comparison",
  request: { base: null, target: { kind: "working_tree" }, merge_base: false },
};

const changes = (patches: Record<string, string>): WorktreeChanges => ({
  base_branch: "master",
  base_unavailable: null,
  comparison: {
    base_commit: "base",
    selected_base_commit: "base",
    target_commit: "head",
    working_tree: true,
    merge_base: false,
  },
  files: Object.entries(patches).map(([path, patch]) => ({
    path,
    old_path: null,
    status: "modified",
    patch,
    marker: null,
    totals: { additions: 1, deletions: 1, binary_files: 0 },
  })),
  totals: { additions: 1, deletions: 1, binary_files: 0 },
});

const PATCH = (line: string) =>
  `diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-old\n+${line}\n`;

it("keeps the shown changes through a background refresh that loads the same diff", async () => {
  const load = commands.loadWorktreeChanges;
  const loaded = vi.fn();
  load.mockImplementation(async () => ({
    status: "ok",
    data: changes({ "a.ts": PATCH("a"), "b.ts": PATCH("b") }),
  }));

  const hook = renderHook(
    (refresh: ChangesRefresh) =>
      useWorktreeChangesLoad("/worktree", QUERY, refresh, loaded),
    { initialProps: { count: 0, background: false } }
  );
  await waitFor(() => { expect(hook.result.current.state.status).toBe("ready"); });
  const shown = hook.result.current;

  hook.rerender({ count: 1, background: true });
  await waitFor(() => { expect(load).toHaveBeenCalledTimes(2); });
  await act(async () => {});

  expect(hook.result.current.state).toBe(shown.state);
  expect(hook.result.current.generation).toBe(shown.generation);
  expect(loaded).toHaveBeenCalledOnce();

  load.mockImplementation(async () => ({
    status: "ok",
    data: changes({ "a.ts": PATCH("a"), "b.ts": PATCH("edited") }),
  }));
  hook.rerender({ count: 2, background: true });
  await waitFor(() =>
    { expect(hook.result.current.generation).toBe(shown.generation + 1); }
  );

  const { state } = hook.result.current;
  expect(state.status === "ready" && required(state.data.files[1]).patch).toBe(
    PATCH("edited")
  );
  expect(loaded).toHaveBeenCalledTimes(2);
});
