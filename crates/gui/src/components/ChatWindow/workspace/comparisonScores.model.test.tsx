import { act, render, screen } from "@testing-library/react";
import { useContext, type ReactNode } from "react";
import { afterEach, expect, it, vi } from "vitest";
import {
  commands,
  type ComparisonScore,
  type ComparisonSnapshot,
  type WorktreeChange,
} from "../../../bindings";
import { useComparisonScores, ComparisonScores } from "./comparisonScores";
import type { WalkStep } from "./hunkWalk/walkSteps";

vi.mock("@tauri-apps/api/core", () => ({ Channel: class {} }));
vi.mock("../../../bindings", () => ({
  commands: { startComparisonScoring: vi.fn(), stopComparisonScoring: vi.fn() },
}));

afterEach(() => {
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

function ComparisonScoreProvider({
  children,
  ...input
}: Parameters<typeof useComparisonScores>[0] & { children: ReactNode }) {
  const scores = useComparisonScores(input);
  return (
    <ComparisonScores.Provider value={scores}>
      {children}
    </ComparisonScores.Provider>
  );
}

function Probe() {
  return (
    <output>
      {useContext(ComparisonScores)
        .map((s) => s.path)
        .join(",")}
    </output>
  );
}

it("matches the selected comparison while results and job acknowledgements arrive out of order", async () => {
  const files: WorktreeChange[] = ["first", "visible"].map((path) => ({
    path,
    old_path: null,
    status: "modified",
    patch: "",
    marker: null,
    totals: { additions: 0, deletions: 0, binary_files: 0 },
  }));
  const steps: WalkStep[] = files.map((change) => ({
    id: change.path,
    path: change.path,
    change,
    piece: null,
    rows: [],
    anchor: { path: change.path },
    added: 0,
    deleted: 0,
    fingerprint: "",
  }));
  const snapshot = (target: string): ComparisonSnapshot => ({
    base_commit: "base",
    selected_base_commit: "base",
    target_commit: target,
    working_tree: false,
    merge_base: false,
  });
  const ready = vi.mocked(commands.startComparisonScoring);
  let acknowledge: (id: string) => void = () => {};
  ready
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          acknowledge = (id) => resolve({ status: "ok", data: id });
        })
    )
    .mockResolvedValue({ status: "ok", data: "second" });
  const view = (comparison: ComparisonSnapshot, directory: string | null) => (
    <ComparisonScoreProvider
      comparison={comparison}
      directory={directory}
      steps={steps}
      files={files}
      activePath="visible"
      root="/worktree"
      title=""
    >
      <Probe />
    </ComparisonScoreProvider>
  );
  const first = snapshot("one");
  const second = snapshot("two");
  const pane = render(view(first, null));
  expect(ready).not.toHaveBeenCalled();
  pane.rerender(view(first, "model"));
  expect(ready.mock.calls[0][2].map((f) => f.path)).toEqual([
    "visible",
    "first",
  ]);
  const emit = (job: number, path: string) => {
    const score: ComparisonScore = {
      path,
      kind: "file",
      end_line: 1,
      line: 1,
      scores: { gguf_sha256: "model", heads: {}, ui_hidden_probes: [] },
      signals: [],
    };
    ready.mock.calls[job][4].onmessage(score);
  };
  act(() => emit(0, "one"));
  expect(screen.getByRole("status")).toHaveTextContent("one");
  pane.rerender(view(second, "model"));
  expect(screen.getByRole("status")).toBeEmptyDOMElement();
  await act(async () => {
    emit(1, "two");
    emit(0, "stale");
    acknowledge("first");
  });
  expect(screen.getByRole("status").textContent).toBe("two");
  expect(commands.stopComparisonScoring).toHaveBeenCalledWith("first");
  await act(async () => pane.unmount());
  expect(commands.stopComparisonScoring).toHaveBeenCalledWith("second");
});

it.each(["command", "transport"])(
  "handles a %s start failure without publishing scores or cancelling an unknown job",
  async (failure) => {
    const report = vi.spyOn(console, "error").mockImplementation(() => {});
    const ready = vi.mocked(commands.startComparisonScoring);
    const reason =
      failure === "command" ? "unavailable" : new Error("transport closed");
    if (typeof reason === "string")
      ready.mockResolvedValueOnce({ status: "error", error: reason });
    else ready.mockRejectedValueOnce(reason);
    const comparison: ComparisonSnapshot = {
      base_commit: "a",
      selected_base_commit: "a",
      target_commit: "b",
      working_tree: false,
      merge_base: false,
    };
    const pane = render(
      <ComparisonScoreProvider
        comparison={comparison}
        directory="model"
        steps={[]}
        files={[]}
        activePath={null}
        root="/worktree"
        title=""
      >
        <Probe />
      </ComparisonScoreProvider>
    );
    await act(async () => {});
    expect(screen.getByRole("status")).toBeEmptyDOMElement();
    await act(async () => pane.unmount());
    expect(report).toHaveBeenCalledExactlyOnceWith(
      "[comparison_scoring]",
      reason
    );
    expect(commands.stopComparisonScoring).not.toHaveBeenCalled();
  }
);
