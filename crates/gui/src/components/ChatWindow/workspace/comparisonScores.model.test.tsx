import { act, render, screen } from "@testing-library/react";
import { useContext, type ReactNode } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands as commandBindings, type ComparisonScore, type ComparisonSnapshot, type WorktreeChange } from "../../../bindings";
import { required } from "../../../test/required";
import { ComparisonScores, useComparisonScores } from "./comparisonScores";

const commands = vi.mocked(commandBindings);
const listeners = new Set<(event: { event: string; id: number; payload: unknown }) => void>();
vi.mock("../../../localServerWs", () => ({
  subscribeLocalServerEvent: (_key: string, cb: (event: { event: string; id: number; payload: unknown }) => void) => {
    listeners.add(cb);
    return Promise.resolve(() => { listeners.delete(cb); });
  },
}));
vi.mock("../../../bindings", () => ({ commands: { startComparisonScoring: vi.fn(), stopComparisonScoring: vi.fn() } }));
beforeEach(() => { listeners.clear(); vi.useFakeTimers({ toFake: ["requestAnimationFrame", "cancelAnimationFrame"] }); });
afterEach(() => { listeners.clear(); vi.useRealTimers(); vi.clearAllMocks(); vi.restoreAllMocks(); });

const nextFrame = () => vi.advanceTimersToNextFrame();
const started = commands.startComparisonScoring;
const emit = (job: number, score: ComparisonScore) => {
  const jobId = required(started.mock.calls[job])[4];
  for (const listener of listeners) {
    listener({ event: "comparison-score", id: 0, payload: { jobId, score } });
  }
};
const change = (path: string, patch = ""): WorktreeChange => ({ path, old_path: null, status: "modified", patch, marker: null, totals: { additions: 0, deletions: 0, binary_files: 0 } });
const snapshot = (target: string): ComparisonSnapshot => ({ base_commit: "base", selected_base_commit: "base", target_commit: target, working_tree: false, merge_base: false });
const fileScore = (path: string, model = "model"): ComparisonScore => ({ path, kind: "file", end_line: 1, line: 1, scores: { gguf_sha256: model, heads: {}, ui_hidden_probes: [] }, signals: [] });
const Provider = ({ children, ...input }: Parameters<typeof useComparisonScores>[0] & { children: ReactNode }) => (
  <ComparisonScores.Provider value={useComparisonScores(input)}>{children}</ComparisonScores.Provider>
);
function Probe({ onRender }: { onRender?: () => void }) {
  const scores = useContext(ComparisonScores); onRender?.();
  return <output>{scores.map((s) => `${s.path}@${s.scores.gguf_sha256}`).join(",")}</output>;
}

it("matches the selected comparison while results and job acknowledgements arrive out of order", async () => {
  let ack: (id: string) => void = () => {};
  started.mockImplementationOnce(() => new Promise((r) => { ack = (id) => { r({ status: "ok", data: id }); }; })).mockResolvedValue({ status: "ok", data: "second" });
  const files = [change("first"), change("visible")];
  const view = (comparison: ComparisonSnapshot, directory: string | null) => <Provider comparison={comparison} directory={directory} files={files} activePath="visible" root="/worktree"><Probe /></Provider>;
  const pane = render(view(snapshot("one"), null));
  expect(started).not.toHaveBeenCalled();
  pane.rerender(view(snapshot("one"), "model"));
  expect(required(started.mock.calls[0])[2].map((f) => f.path)).toEqual(["visible", "first"]);
  act(() => { emit(0, fileScore("one")); nextFrame(); });
  expect(screen.getByRole("status")).toHaveTextContent("one@model");
  pane.rerender(view(snapshot("two"), "model"));
  expect(screen.getByRole("status")).toBeEmptyDOMElement();
  await act(async () => { emit(1, fileScore("two")); emit(0, fileScore("stale")); nextFrame(); ack("first"); });
  expect(screen.getByRole("status").textContent).toBe("two@model");
  expect(commands.stopComparisonScoring).toHaveBeenCalledWith("first");
  await act(async () => { pane.unmount(); });
  expect(commands.stopComparisonScoring).toHaveBeenCalledWith("second");
});

it.each(["command", "transport"])("handles a %s start failure without publishing or stopping", async (failure) => {
  const report = vi.spyOn(console, "error").mockImplementation(() => {});
  const reason = failure === "command" ? "unavailable" : new Error("transport closed");
  if (typeof reason === "string") started.mockResolvedValueOnce({ status: "error", error: reason });
  else started.mockRejectedValueOnce(reason);
  const pane = render(<Provider comparison={snapshot("b")} directory="model" files={[]} activePath={null} root="/worktree"><Probe /></Provider>);
  await act(async () => {});
  expect(screen.getByRole("status")).toBeEmptyDOMElement();
  await act(async () => { pane.unmount(); });
  expect(report).toHaveBeenCalledExactlyOnceWith("[comparison_scoring]", reason);
  expect(commands.stopComparisonScoring).not.toHaveBeenCalled();
});

it("keeps scores during rescore until replaced and batches bursts per frame", async () => {
  started.mockResolvedValue({ status: "ok", data: "job" });
  const renders = vi.fn();
  const view = (comparison: ComparisonSnapshot, files: WorktreeChange[]) => <Provider comparison={comparison} directory="model" files={files} activePath={null} root="/worktree"><Probe onRender={renders} /></Provider>;
  const pane = render(view(snapshot("head"), [change("kept", "+a"), change("edited", "+b")]));
  renders.mockClear();
  act(() => { emit(0, fileScore("kept", "v1")); emit(0, fileScore("edited", "v1")); });
  expect(renders).not.toHaveBeenCalled();
  act(() => nextFrame());
  expect(renders).toHaveBeenCalledOnce();
  expect(screen.getByRole("status")).toHaveTextContent("kept@v1,edited@v1");
  pane.rerender(view(snapshot("head"), [change("kept", "+a"), change("edited", "+c")]));
  expect(screen.getByRole("status")).toHaveTextContent("kept@v1,edited@v1");
  act(() => { emit(1, fileScore("edited", "v2")); nextFrame(); });
  expect(screen.getByRole("status")).toHaveTextContent("kept@v1,edited@v2");
  pane.rerender(view(snapshot("other"), [change("kept", "+a")]));
  act(() => nextFrame());
  expect(screen.getByRole("status")).toBeEmptyDOMElement();
  await act(async () => { pane.unmount(); });
});
