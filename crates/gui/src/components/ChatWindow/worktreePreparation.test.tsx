import { required } from "../../test/required";
import { act, render, screen, waitFor } from "@testing-library/react";
import { useEffect } from "react";
import { afterEach, expect, it, vi } from "vitest";
import { WorktreeChanges } from "./WorktreeChanges";
import type { AllChangesViewProps } from "./workspace/AllChangesView";
import { preparePatches } from "../thread/toolChange/preparePatches";
import type { BackgroundOutputs, BackgroundTask } from "../../background/types";

const state = vi.hoisted(() => ({
  load: vi.fn(), refresh: () => {}, mounts: 0,
  jobs: [] as Array<{ task: Extract<BackgroundTask, { kind: "patch" }>; signal: AbortSignal; resolve(v: BackgroundOutputs["patch"]): void }>,
}));

vi.mock("../../bindings", () => ({
  commands: {
    listComparisonChoices: vi.fn().mockResolvedValue({ status: "ok", data: [] }),
    loadWorktreeChanges: state.load,
    listWorktreeDirectory: vi.fn(async () => ({ status: "ok", data: { entries: [], truncated: false } })),
  },
}));
vi.mock("../../background/client", () => ({
  backgroundClient: {
    run: (task: Extract<BackgroundTask, { kind: "patch" }>, signal: AbortSignal) =>
      new Promise<BackgroundOutputs["patch"]>((resolve) => state.jobs.push({ task, signal, resolve })),
  },
}));
vi.mock("../thread/toolChange/useWorktreeDelta", () => ({ preloadDiffRenderer: () => {} }));
vi.mock("./workspace/useWorktreeWatch", () => ({ useWorktreeWatch: (_p: string, refresh: () => void) => { state.refresh = refresh; return null; } }));
vi.mock("./workspace/AllChangesView", () => ({
  default: function View({ files, parsedPatches }: AllChangesViewProps) {
    useEffect(() => { state.mounts++; }, []);
    return <div data-testid="diff-view">{required(files[0]).path}:{required(required(parsedPatches[0]).reviewFiles[0]).newPath}</div>;
  },
}));

const loaded = (path: string) => ({
  status: "ok",
  data: {
    files: [{ path, old_path: null, status: "modified", marker: null, totals: { additions: 1, deletions: 1, binary_files: 0 }, patch: `diff --git a/${path} b/${path}\n--- a/${path}\n+++ b/${path}\n@@ -1 +1 @@\n-a\n+b\n` }],
    base_branch: "master", base_unavailable: null,
    comparison: { base_commit: "base", selected_base_commit: "base", target_commit: "head", working_tree: true, merge_base: true },
    totals: { additions: 1, deletions: 1, binary_files: 0 },
  },
});
const finish = (i: number) => act(async () => { required(state.jobs[i]).resolve(preparePatches(required(state.jobs[i]).task)); });

afterEach(() => { state.jobs.length = 0; state.load.mockReset(); state.mounts = 0; vi.unstubAllGlobals(); });

it("publishes parsed metadata atomically and keeps diff viewport mounted during refresh", async () => {
  vi.stubGlobal("Worker", class {});
  state.load.mockResolvedValueOnce(loaded("a.ts")).mockResolvedValueOnce(loaded("b.ts"));
  render(<WorktreeChanges sessionId="chat" worktreePath="/worktree" />);
  await waitFor(() => { expect(state.jobs).toHaveLength(1); });
  await finish(0);
  const viewport = await screen.findByTestId("diff-view");
  expect(viewport).toHaveTextContent("a.ts:a.ts");

  act(() => { state.refresh(); });
  await waitFor(() => { expect(state.jobs).toHaveLength(2); });
  expect(screen.getByTestId("diff-view")).toBe(viewport);
  expect(viewport).toHaveTextContent("a.ts:a.ts");
  await finish(1);
  expect(screen.getByTestId("diff-view")).toBe(viewport);
  expect(viewport).toHaveTextContent("b.ts:b.ts");
  expect(state.mounts).toBe(1);
});

it("aborts worker preparation on worktree replacement and rejects its late result", async () => {
  vi.stubGlobal("Worker", class {});
  state.load.mockResolvedValueOnce(loaded("old.ts")).mockResolvedValueOnce(loaded("new.ts"));
  const view = render(<WorktreeChanges sessionId="chat" worktreePath="/old" />);
  await waitFor(() => { expect(state.jobs).toHaveLength(1); });
  view.rerender(<WorktreeChanges sessionId="chat" worktreePath="/new" />);
  await waitFor(() => { expect(state.jobs).toHaveLength(2); });
  expect(required(state.jobs[0]).signal.aborted).toBe(true);
  await finish(0); expect(screen.queryByTestId("diff-view")).toBeNull();
  await finish(1); expect(await screen.findByTestId("diff-view")).toHaveTextContent("new.ts:new.ts");
});
