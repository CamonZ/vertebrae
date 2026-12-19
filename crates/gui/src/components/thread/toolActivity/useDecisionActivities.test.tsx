import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { commands } from "../../../bindings";
import { applyDecisions, decisionSources, useDecisionActivities } from "./useDecisionActivities";
import type { ActivityAnalysis } from "./types";

vi.mock("../../../bindings", () => ({ commands: { classifyToolOperations: vi.fn() } }));
const scope = vi.hoisted(() => ({ projectPath: null as string | null }));
vi.mock("../../../stores/chatStore", () => ({
  useChatStore: (selector: (state: unknown) => unknown) =>
    selector({ sessions: { a: { projectPath: scope.projectPath }, b: { projectPath: scope.projectPath } } }),
}));

const classify = vi.mocked(commands.classifyToolOperations);
const mkRow = (source: string, eligible = true): ActivityAnalysis => ({
  operations: [{ activities: [], source, relationships: ["on success"], decisionEligible: eligible, unresolved: "Unsupported executable" }],
});

beforeEach(() => { classify.mockReset(); scope.projectPath = null; });

it("bounds decisionSources, filters unknown labels, and never overwrites deterministic entries", () => {
  const rows = [
    mkRow("opaque", false),
    mkRow("x".repeat(4097)),
    { operations: [{ source: "git status", activities: ["Git inspection"], relationships: [] }] },
    ...Array.from({ length: 30 }, (_, i) => mkRow(`u-${String(i)}`)),
  ];
  expect(decisionSources(rows)).toEqual(Array.from({ length: 16 }, (_, i) => `u-${String(i)}`));
  expect(applyDecisions([mkRow("toString")], {}).at(0)?.operations.at(0)?.activities).toEqual([]);

  const mixed: ActivityAnalysis = {
    operations: [
      { source: "py", activities: ["source inspection"], targets: ["a.txt"], relationships: [], decisionEligible: true },
      { source: "py", activities: ["checks"], relationships: [], decisionEligible: false },
    ],
  };
  const enriched = applyDecisions([mixed], { py: ["source inspection", "file edits", "made-up"] });
  expect(enriched.at(0)?.operations.at(0)).toMatchObject({
    activities: ["source inspection", "file edits"],
    inferredActivities: ["file edits"],
    targets: ["a.txt"],
  });
  expect(enriched.at(0)?.operations.at(1)).toEqual(mixed.operations.at(1));
});

it("skips collapsed/unscoped groups, enriches when open, and discards stale session/project responses", async () => {
  const idle = renderHook(({ open, id }) => useDecisionActivities([mkRow("m")], id, open), {
    initialProps: { open: false, id: "a" as string | null },
  });
  idle.rerender({ open: true, id: null });
  await act(async () => Promise.resolve());
  expect(classify).not.toHaveBeenCalled();

  let finish: ((v: Awaited<ReturnType<typeof classify>>) => void) | undefined;
  scope.projectPath = "/project-a";
  classify.mockImplementationOnce(() => new Promise((r) => { finish = r; }));
  classify.mockResolvedValue({ status: "ok", data: [["checks"]] });

  const view = renderHook(({ id }) => useDecisionActivities([mkRow("opaque")], id, true), {
    initialProps: { id: "a" },
  });
  scope.projectPath = "/project-b";
  view.rerender({ id: "a" });
  await act(async () => { finish?.({ status: "ok", data: [["file edits"]] }); await Promise.resolve(); });
  await waitFor(() => { expect(view.result.current.at(0)?.operations.at(0)?.activities).toEqual(["checks"]); });
  expect(classify).toHaveBeenNthCalledWith(1, ["opaque"], "/project-a", "a");
  expect(classify).toHaveBeenNthCalledWith(2, ["opaque"], "/project-b", "a");
});
