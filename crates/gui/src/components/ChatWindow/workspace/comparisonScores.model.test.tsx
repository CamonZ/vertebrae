import { act, render, screen } from "@testing-library/react";
import { useContext, type ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  commands,
  type ComparisonScore,
  type ComparisonSnapshot,
  type WorktreeChange,
} from "../../../bindings";
import { useComparisonScores, ComparisonScores } from "./comparisonScores";

vi.mock("@tauri-apps/api/core", () => ({ Channel: class {} }));
vi.mock("../../../bindings", () => ({
  commands: { startComparisonScoring: vi.fn(), stopComparisonScoring: vi.fn() },
}));

beforeEach(() => {
  vi.useFakeTimers({
    toFake: ["requestAnimationFrame", "cancelAnimationFrame"],
  });
});

afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
  vi.restoreAllMocks();
});

const nextFrame = () => vi.advanceTimersToNextFrame();

const change = (path: string, patch = ""): WorktreeChange => ({
  path,
  old_path: null,
  status: "modified",
  patch,
  marker: null,
  totals: { additions: 0, deletions: 0, binary_files: 0 },
});

const snapshot = (target: string): ComparisonSnapshot => ({
  base_commit: "base",
  selected_base_commit: "base",
  target_commit: target,
  working_tree: false,
  merge_base: false,
});

const fileScore = (path: string, model = "model"): ComparisonScore => ({
  path,
  kind: "file",
  end_line: 1,
  line: 1,
  scores: { gguf_sha256: model, heads: {}, ui_hidden_probes: [] },
  signals: [],
});

const started = vi.mocked(commands.startComparisonScoring);

const emit = (job: number, score: ComparisonScore) =>
  started.mock.calls[job][3].onmessage(score);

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
  const files = [change("first"), change("visible")];
  const ready = started;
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
      files={files}
      activePath="visible"
      root="/worktree"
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
  act(() => {
    emit(0, fileScore("one"));
    nextFrame();
  });
  expect(screen.getByRole("status")).toHaveTextContent("one");
  pane.rerender(view(second, "model"));
  expect(screen.getByRole("status")).toBeEmptyDOMElement();
  await act(async () => {
    emit(1, fileScore("two"));
    emit(0, fileScore("stale"));
    nextFrame();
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
        files={[]}
        activePath={null}
        root="/worktree"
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

function ScoreList() {
  return (
    <output>
      {useContext(ComparisonScores)
        .map((s) => `${s.path}@${s.scores.gguf_sha256}`)
        .join(",")}
    </output>
  );
}

it("keeps the shown scores through a rescore of the same comparison until replacements arrive", async () => {
  started.mockResolvedValue({ status: "ok", data: "job" });
  const view = (comparison: ComparisonSnapshot, files: WorktreeChange[]) => (
    <ComparisonScoreProvider
      comparison={comparison}
      directory="model"
      files={files}
      activePath={null}
      root="/worktree"
    >
      <ScoreList />
    </ComparisonScoreProvider>
  );
  const pane = render(
    view(snapshot("head"), [change("kept", "+a"), change("edited", "+b")])
  );
  act(() => {
    emit(0, fileScore("kept", "v1"));
    emit(0, fileScore("edited", "v1"));
    nextFrame();
  });

  pane.rerender(
    view(snapshot("head"), [change("kept", "+a"), change("edited", "+c")])
  );
  expect(started).toHaveBeenCalledTimes(2);
  expect(screen.getByRole("status")).toHaveTextContent("kept@v1,edited@v1");

  act(() => {
    emit(1, fileScore("edited", "v2"));
    nextFrame();
  });
  expect(screen.getByRole("status")).toHaveTextContent("kept@v1,edited@v2");

  act(() => emit(1, fileScore("kept", "v2")));
  pane.rerender(view(snapshot("other"), [change("kept", "+a")]));
  act(() => nextFrame());
  expect(screen.getByRole("status")).toBeEmptyDOMElement();

  await act(async () => pane.unmount());
});

it("applies a burst of scores arriving within one frame as one update", async () => {
  started.mockResolvedValue({ status: "ok", data: "job" });
  const renders = vi.fn();
  function CountedProbe() {
    const scores = useContext(ComparisonScores);
    renders();
    return <output>{scores.length}</output>;
  }
  const pane = render(
    <ComparisonScoreProvider
      comparison={snapshot("head")}
      directory="model"
      files={[change("a.ts")]}
      activePath={null}
      root="/worktree"
    >
      <CountedProbe />
    </ComparisonScoreProvider>
  );
  renders.mockClear();

  const burst = Array.from({ length: 200 }, (_, line) => ({
    ...fileScore("a.ts"),
    kind: "block" as const,
    line,
    end_line: line,
  }));
  act(() => burst.forEach((score) => emit(0, score)));
  expect(renders).not.toHaveBeenCalled();

  act(() => nextFrame());
  expect(renders).toHaveBeenCalledOnce();
  expect(screen.getByRole("status")).toHaveTextContent("200");

  await act(async () => pane.unmount());
});
