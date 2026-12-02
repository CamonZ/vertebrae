import { chooseDropdownValue } from "../../test/dropdown";
import { drawnLeads } from "../MachineDiagram/flow/railTestHelpers";
import {
  act,
  cleanup,
  fireEvent,
  render,
  waitFor,
} from "../../test/test-utils";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands, type Step } from "../../bindings";
import { listen } from "@tauri-apps/api/event";
import type { WebSocketStatus } from "../../hooks/useWebSocketStatus";
import { NO_FACTORY_SCOPE } from "../../utils/workflowFactory";
import { useFactoryFilterStore } from "../../stores/factoryFilterStore";
import { useEntityPanelStore } from "../../stores/entityPanelStore";
import {
  getProjectScopeGeneration,
  resetProjectScopedStores,
} from "../../stores/projectScopedStores";
import { queryClient, queryKeys } from "../../query";
import * as compiler from "../MachineDiagram/flow/compile";
import type {
  LayoutRequest,
  LayoutResponse,
} from "../MachineDiagram/flow/layoutClient";
import { elk } from "../../hooks/useElkLayout";
import { layoutFlow, resetLayoutCache } from "../MachineDiagram/flow/layout";
import { route, routePath } from "../MachineDiagram/route";
import { WorkflowAtlas } from "./WorkflowAtlas";
import { fixture, step, workflow } from "./adapter/machineFlow.fixture";
import { machineId } from "./adapter/buildMachineFlow";

/** The visible canvas (factory flow or step graph) after layout completes. */
const scene = (v: ReturnType<typeof render>) =>
  v.container.querySelector(
    '[aria-label="Factory flow"], [aria-label="Workflow step graph"]'
  );
/** The interactive part of a part id, once drawn. */
const partEl = (v: ReturnType<typeof render>, id: string) =>
  v.container.querySelector(`[data-part-id="${id}"]`);

// Only the worker transport is simulated. Replies execute real ELK, bus routing
// and cache; the production hook recompiles with layoutFrom before rendering.
const transport = vi.hoisted(() => {
  const requests: { request: LayoutRequest; worker: Worker }[] = [];
  class Worker {
    onmessage: ((event: { data: LayoutResponse }) => void) | null = null;
    onerror: ((event: { message: string }) => void) | null = null;
    terminate() {}
    postMessage(request: LayoutRequest) {
      requests.push({ request, worker: this });
    }
  }
  vi.stubGlobal("Worker", Worker);
  return { requests };
});
const data = vi.hoisted(() => ({ summary: vi.fn(), steps: vi.fn() }));
vi.mock("../../hooks/usePipelineSummary", () => ({
  usePipelineSummary: () => data.summary(),
}));
vi.mock("../../hooks/useStep", () => ({
  useSteps: (ids: string[]) => data.steps(ids),
}));
vi.mock("./hooks/useRunConsoleTasks", () => ({
  useRunConsoleTasks: () => ({ tasks: [], isLoading: false, error: null }),
}));
let input = fixture();
beforeEach(() => {
  resetLayoutCache();
  input = fixture();
  transport.requests.length = 0;
  data.summary.mockImplementation(() => ({
    summary: input.summary,
    isLoading: false,
    error: null,
  }));
  data.steps.mockClear();
  data.steps.mockImplementation((ids: string[]) =>
    ids.map(
      (id) =>
        ({
          step_type: "route",
          config: { route_config: input.configs.get(id) },
        }) as Step
    )
  );
  useFactoryFilterStore.getState().setFactoryName("factory");
  useEntityPanelStore.getState().reset();
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(1200);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(800);
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});
async function reply(index: number) {
  const { request, worker } = transport.requests[index];
  const layout = await layoutFlow(request.flow);
  await act(async () => {
    worker.onmessage?.({ data: { id: request.id, layout } });
  });
  return layout;
}
/**
 * Shows the named workflows' steps on the factory canvas from the list beside
 * it, then lays out the result (earlier pending requests are retired).
 */
async function showSteps(v: ReturnType<typeof render>, ...names: string[]) {
  for (const name of names)
    fireEvent.click(v.getByTestId(`atlas-workflow-row-${name}`));
  return reply(transport.requests.length - 1);
}
const paths = (v: ReturnType<typeof render>) =>
  [...v.container.querySelectorAll(".md-wire path")].map((p) =>
    p.getAttribute("d")
  );

/**
 * Membership oracle for a search on the step canvas: only the parts in
 * `matches` (and rails entirely between them) stay lit; the workflow region
 * dims unless it matches.
 */
function expectSearch(
  v: ReturnType<typeof render>,
  d: compiler.DiagramTimeline,
  matches: ReadonlySet<string>
) {
  for (const region of d.regions) {
    const el = v.container.querySelector(`[data-region-id="${region.id}"]`)!;
    expect(el.hasAttribute("data-search-dim")).toBe(!matches.has(region.id));
  }
  for (const part of d.parts) {
    const el = v.container.querySelector(`[data-scene-part="${part.id}"]`)!;
    expect(el.hasAttribute("data-search-dim")).toBe(!matches.has(part.id));
  }
  for (const rail of d.rails) {
    const el = v.container.querySelector(
      `[data-rail-id="${rail.id}"]`
    )!.parentElement!;
    expect(el.hasAttribute("data-search-dim")).toBe(
      !matches.has(rail.from.part) || !matches.has(rail.to.part)
    );
  }
}

it("integrates the real steps graph and preserves routes/camera/compile counts under live interaction", async () => {
  const compile = vi.spyOn(compiler, "compileFlow");
  const elkCalls = vi.spyOn(elk, "layout");
  const v = render(<WorkflowAtlas />);

  expect(transport.requests).toHaveLength(1);
  expect(scene(v)).toBeNull();
  await reply(0);
  await waitFor(() => expect(scene(v)).not.toBeNull());
  // Route configs are read only for workflows drawn at step level.
  expect(data.steps).toHaveBeenLastCalledWith([]);
  await showSteps(v, "a", "b", "empty");
  expect(data.steps).toHaveBeenLastCalledWith(["choose"]);
  await waitFor(() => expect(scene(v)).not.toBeNull());
  const result = compile.mock.results.at(-1)!.value as compiler.CompileResult;
  if (!result.ok) throw new Error(JSON.stringify(result.errors));
  const d = result.flow.arrangements[0];
  const requests = transport.requests.length;
  expect(elkCalls.mock.calls.length).toBeGreaterThan(0);
  expect(d.regions).toHaveLength(3);
  const a = input.summary.workflows[0];
  expect(d.regions.find((r) => r.label === "a")!.parts).toHaveLength(
    a.workflow_steps.length + 1
  );
  const toB = machineId("step", "b", "end");
  const toEmpty = machineId("workflow", "empty");
  expect(paths(v)).toEqual(
    d.rails.map((r) => routePath(route(r.points, undefined, r)))
  );
  // Station mechanisms keep their own tracks; no gallery lead is drawn.
  expect(drawnLeads(v.container)).toEqual([]);
  const handoff = d.rails.find(
    (r) => r.id === machineId("handoff", "explicit")
  )!;
  expect(handoff.from.part).toBe(machineId("workflow", "a"));
  expect(handoff.to.part).toBe(toB);
  // The route decision leaving for workflow empty ends at its stub too.
  expect(d.rails.some((r) => r.to.part === toEmpty)).toBe(true);
  expect(
    d.parts.find((p) => p.id === machineId("step", "a", "typed"))!.position.x
  ).toBeGreaterThan(
    d.parts.find((p) => p.id === machineId("step", "a", "llm"))!.position.x
  );
  fireEvent.click(v.getByRole("button", { name: "Zoom in" }));
  const camera = () =>
    v.container.querySelector<HTMLElement>(".uv-machine-scene")!.style
      .transform;
  const originalCamera = camera(),
    originalPaths = paths(v),
    calls = compile.mock.calls.length,
    initialLayouts = elkCalls.mock.calls.length;
  for (let n = 1; n <= 8; n++) {
    input = structuredClone(input);
    input.summary.workflows[0].workflow_steps[0].pipeline_counts = {
      epic: n,
      ticket: n,
      task: n,
      active: n,
    };
    v.rerender(<WorkflowAtlas />);
    expect(
      v.getAllByLabelText(new RegExp(`${3 * n} parked, ${n} active`)).length
    ).toBeGreaterThan(0);
    const part = partEl(v, machineId("step", "a", "llm"))!;
    fireEvent.keyDown(part, { key: "Enter" });
    expect(useEntityPanelStore.getState().selection).toMatchObject({
      type: "step",
      workflowId: "a",
      stepId: "llm",
    });
    act(() => useEntityPanelStore.getState().close());
    const header = v.container.querySelector(
      `[data-region-header="${machineId("region", "a")}"]`
    )!;
    fireEvent.mouseEnter(header);
    fireEvent.keyDown(header, { key: "Enter" });
    fireEvent.mouseLeave(header);
    expect(useEntityPanelStore.getState().selection).toMatchObject({
      type: "workflow",
      workflowId: "a",
    });
    // Keep the inspector open: selection must not suppress the search. Only
    // the stub naming b matches.
    fireEvent.change(v.getByPlaceholderText("Find a step or workflow…"), {
      target: { value: "end" },
    });
    expectSearch(v, d, new Set([toB]));
    fireEvent.mouseEnter(header);
    expect(v.container.querySelectorAll("[data-search-dim]")).toHaveLength(0);
    fireEvent.mouseLeave(header);
    expectSearch(v, d, new Set([toB]));
    fireEvent.click(part);
    expect(useEntityPanelStore.getState().selection).toMatchObject({
      type: "step",
      stepId: "llm",
    });
    expectSearch(v, d, new Set([toB]));
    act(() =>
      useEntityPanelStore
        .getState()
        .setHoveredEdge(machineId("handoff", "explicit"))
    );
    expect(v.container.querySelectorAll("[data-search-dim]")).toHaveLength(0);
    act(() => useEntityPanelStore.getState().setHoveredEdge(null));
    expectSearch(v, d, new Set([toB]));
    expect(camera()).toBe(originalCamera);
    expect(paths(v)).toEqual(originalPaths);
    expect(compile).toHaveBeenCalledTimes(calls);
    expect(elkCalls).toHaveBeenCalledTimes(initialLayouts);
    expect(transport.requests).toHaveLength(requests);
  }
  input.configs = new Map([
    [
      "choose",
      {
        rules: [
          { id: "new", transition: { type: "intra_workflow", step_id: "llm" } },
        ],
      },
    ],
  ]);
  v.rerender(<WorkflowAtlas />);
  expect(scene(v)).toBeNull();
  expect(transport.requests).toHaveLength(requests + 1);
  await reply(requests);
  await waitFor(() => expect(scene(v)).not.toBeNull());
  expect(compile).toHaveBeenCalledTimes(calls + 2);
  expect(elkCalls.mock.calls.length).toBeGreaterThan(initialLayouts);
}, 30_000);

it("retires old factory/project replies and unmounts, shows worker-error fallback and recovers on retry", async () => {
  const v = render(<WorkflowAtlas />);
  input.summary.workflows.push({
    ...workflow("other", [step("other-step", "execute", 0)]),
    factory_name: "other",
  });
  act(() => useFactoryFilterStore.getState().setFactoryName("other"));
  v.rerender(<WorkflowAtlas />);
  expect(transport.requests).toHaveLength(2);
  await reply(1);
  expect(scene(v)).not.toBeNull();
  await reply(0);
  expect(
    v.container.querySelector(
      `[data-scene-part="${machineId("step", "a", "llm")}"]`
    )
  ).toBeNull();
  act(() => {
    resetProjectScopedStores();
    useFactoryFilterStore.getState().setFactoryName("other");
  });
  expect(scene(v)).toBeNull();
  expect(transport.requests).toHaveLength(3);
  const pending = transport.requests[2];
  await act(async () =>
    pending.worker.onmessage?.({
      data: { id: pending.request.id, error: "worker test failure" },
    })
  );
  await waitFor(() =>
    expect(v.getByRole("alert")).toHaveTextContent(
      "Showing a simplified layout"
    )
  );
  expect(scene(v)).not.toBeNull();
  fireEvent.click(v.getByRole("button", { name: "Retry layout" }));
  expect(scene(v)).toBeNull();
  await reply(3);
  await waitFor(() => expect(scene(v)).not.toBeNull());
  expect(v.queryByRole("alert")).toBeNull();
  input = structuredClone(input);
  input.summary.workflows.at(-1)!.name = "changed while pending";
  v.rerender(<WorkflowAtlas />);
  expect(scene(v)).toBeNull();
  v.unmount();
  await reply(4);
  expect(v.container).toBeEmptyDOMElement();
});

it("joins the declared handoffs per workflow pair in a dense nonplanar factory", async () => {
  input.summary.workflows = ["a", "b", "c", "x", "y", "z"].map((id) =>
    workflow(id)
  );
  for (const source of input.summary.workflows.slice(0, 3)) {
    source.transitions = ["x", "y", "z", "x"].map((target, i) => ({
      id: `${source.id}-${i}`,
      from_workflow_id: source.id,
      to_workflow_id: target,
      target_step_id: null,
      label: `${source.id} to ${target} ${i}`,
    }));
  }
  input.configs.clear();
  const compile = vi.spyOn(compiler, "compileFlow");
  const v = render(<WorkflowAtlas />);
  const layout = await reply(0);
  await waitFor(() => expect(scene(v)).not.toBeNull());
  const result = compile.mock.results.at(-1)!.value as compiler.CompileResult;
  if (!result.ok) throw new Error("compile failed");
  const d = result.flow.arrangements[0];
  // a-0 and a-3 both go a → x: one rail carrying both transitions, so nine
  // handoff rails. Each of a, b and c also gets a "Starts here" rail: nothing
  // inside the factory feeds them.
  expect(d.rails).toHaveLength(12);
  expect(new Set(d.rails.map((r) => r.id)).size).toBe(12);
  for (const rail of d.rails) {
    expect(rail.points).toEqual(layout.routes![rail.id].points);
    expect(rail.jumps).toEqual(layout.routes![rail.id].jumps);
    expect(rail.cornerRadii).toEqual(layout.routes![rail.id].cornerRadii);
  }
  expect(paths(v)).toEqual(
    d.rails.map((r) => routePath(route(r.points, undefined, r)))
  );
  const original = paths(v);
  // The inspector's handoff row names one backend transition; its rail lights.
  act(() => useEntityPanelStore.getState().setHoveredEdge("a-3"));
  expect(paths(v)).toEqual(original);
  expect(v.container.querySelectorAll("[data-emphasis]")).toHaveLength(1);
});

it("ignores retired topology success/failure after a newer layout and recovers from a crashed worker", async () => {
  const v = render(<WorkflowAtlas />);
  const station = (name: string) => v.queryByTestId(`workflow-station-${name}`);
  input = structuredClone(input);
  input.summary.workflows[0].name = "intermediate topology";
  v.rerender(<WorkflowAtlas />);
  input = structuredClone(input);
  input.summary.workflows[0].name = "current topology";
  v.rerender(<WorkflowAtlas />);
  expect(transport.requests).toHaveLength(3);
  await reply(2);
  expect(station("current topology")).toBeInTheDocument();
  await reply(0);
  const stale = transport.requests[1];
  await act(async () =>
    stale.worker.onmessage?.({
      data: { id: stale.request.id, error: "retired failure" },
    })
  );
  expect(v.queryByRole("alert")).toBeNull();
  expect(station("current topology")).toBeInTheDocument();
  input = structuredClone(input);
  input.summary.workflows[0].name = "after crash";
  v.rerender(<WorkflowAtlas />);
  await act(async () =>
    transport.requests[3].worker.onerror?.({ message: "worker crashed" })
  );
  await waitFor(() =>
    expect(v.getByRole("alert")).toHaveTextContent("simplified layout")
  );
  fireEvent.click(v.getByRole("button", { name: "Retry layout" }));
  await reply(4);
  await waitFor(() => expect(v.queryByRole("alert")).toBeNull());
  expect(station("after crash")).toBeInTheDocument();
});

it("keeps geometry and camera on an equivalent reconnect refetch and refreshes changed topology", async () => {
  // Use the production summary and WebSocket hooks. Only Tauri's command/event
  // boundary is controlled; reconnection must actually refetch through React Query.
  const actual = await vi.importActual<
    typeof import("../../hooks/usePipelineSummary")
  >("../../hooks/usePipelineSummary");
  // The app mounts the summary's event sync globally, beside the Atlas query.
  data.summary.mockImplementation(() => {
    actual.usePipelineSummarySync();
    return actual.usePipelineSummary();
  });
  const fetchSummary = vi
    .spyOn(commands, "getPipelineSummary")
    .mockImplementation(async () => ({
      status: "ok",
      data: structuredClone(input.summary),
    }));
  vi.spyOn(commands, "getWebsocketStatus").mockResolvedValue({
    status: "ok",
    data: "connected",
  });
  const compile = vi.spyOn(compiler, "compileFlow");
  const elkCalls = vi.spyOn(elk, "layout");
  const v = render(<WorkflowAtlas />);
  await waitFor(() => expect(transport.requests).toHaveLength(1));
  await reply(0);
  await waitFor(() => expect(scene(v)).not.toBeNull());
  fireEvent.click(v.getByRole("button", { name: "Zoom in" }));
  const camera = () =>
    v.container.querySelector<HTMLElement>(".uv-machine-scene")!.style
      .transform;
  const originalCamera = camera(),
    originalPaths = paths(v);
  expect(compile).toHaveBeenCalledTimes(2);
  expect(elkCalls.mock.calls.length).toBeGreaterThan(0);
  const initialLayouts = elkCalls.mock.calls.length;
  const reconnect = async (expectedFetches: number) => {
    const listener = vi
      .mocked(listen)
      .mock.calls.find(([name]) => name === "websocket-state-changed")![1];
    const emitStatus = async (payload: WebSocketStatus) =>
      act(async () =>
        listener({ event: "websocket-state-changed", id: 1, payload })
      );
    await emitStatus("reconnecting");
    await emitStatus("connected");
    await waitFor(() =>
      expect(fetchSummary).toHaveBeenCalledTimes(expectedFetches)
    );
    // Wait for the refetch result to enter the real project-scoped query cache.
    await waitFor(() =>
      expect(
        queryClient.getQueryData(
          queryKeys.pipelineSummary(getProjectScopeGeneration())
        )
      ).toEqual(input.summary)
    );
  };
  input = structuredClone(input);
  input.summary.workflows[0].workflow_steps[0].pipeline_counts = {
    epic: 1,
    ticket: 1,
    task: 1,
    active: 1,
  };
  // Initial connection also refetches after the mount query.
  expect(fetchSummary).toHaveBeenCalledTimes(2);
  await reconnect(3);
  await waitFor(() =>
    expect(v.getAllByLabelText(/3 parked, 1 active/).length).toBeGreaterThan(0)
  );
  // The fetch really returned another object; count changes also force a render
  // even when React Query's structural sharing retains equal topology fields.
  expect(camera()).toBe(originalCamera);
  expect(paths(v)).toEqual(originalPaths);
  expect(compile).toHaveBeenCalledTimes(2);
  expect(elkCalls).toHaveBeenCalledTimes(initialLayouts);
  expect(transport.requests).toHaveLength(1);
  input = structuredClone(input);
  // Two more steps widen b's station (its frame fits four lamps), a change of
  // geometry; a third lamp alone would fit the same frame and layout.
  input.summary.workflows[1].workflow_steps.push(
    { ...step("reconnected-step", "execute", 2), workflow_id: "b" },
    { ...step("reconnected-step-2", "execute", 3), workflow_id: "b" }
  );
  await reconnect(4);
  await waitFor(() => expect(transport.requests).toHaveLength(2));
  expect(scene(v)).toBeNull();
  await reply(1);
  await waitFor(() => expect(scene(v)).not.toBeNull());
  expect(compile).toHaveBeenCalledTimes(4);
  expect(elkCalls.mock.calls.length).toBeGreaterThan(initialLayouts);
  expect(
    v.getByTestId("workflow-station-b").querySelector("[data-part-id]")
  ).toHaveAttribute("aria-label", expect.stringMatching(/4 steps/));
});

it("reports deterministic compile errors without offering a layout retry", async () => {
  input.summary.workflows[0].workflow_steps.push(
    input.summary.workflows[0].workflow_steps[0]
  );
  const v = render(<WorkflowAtlas />);
  // A station draws no step parts, so the error shows once a's steps do.
  await reply(0);
  fireEvent.click(v.getByTestId("atlas-workflow-row-a"));

  expect(v.getByRole("alert")).toHaveTextContent(
    "Unable to compile factory flow"
  );
  expect(v.queryByRole("button", { name: "Retry layout" })).toBeNull();
  expect(transport.requests).toHaveLength(1);
  expect(scene(v)).toBeNull();
});

it("expands a cross-factory handoff on the same factory canvas", async () => {
  input.summary.workflows[1].factory_name = "delivery";
  const v = render(<WorkflowAtlas />);
  await reply(0);
  const graph = v.getByTestId("atlas-graph");
  expect(partEl(v, machineId("step", "b", "end"))).toBeNull();
  fireEvent.click(partEl(v, machineId("stub", "out", "a", "b"))!);
  await reply(1);
  expect(v.getByTestId("atlas-graph")).toBe(graph);
  expect(partEl(v, machineId("step", "b", "end"))).toBeInTheDocument();
  // The factory's own workflow stays a station.
  expect(partEl(v, machineId("workflow", "a"))).toBeInTheDocument();
  expect(useFactoryFilterStore.getState().factoryName).toBe("factory");
});

it("defers layout and route reads until selection and retires pending work on project change", async () => {
  input.summary.workflows.push(
    workflow("outside", [step("outside-route", "route", 0)])
  );
  act(() => useFactoryFilterStore.getState().reset());
  const v = render(<WorkflowAtlas />);
  const picker = () => v.getByLabelText("Starting workflow");
  expect(transport.requests).toHaveLength(0);
  expect(data.steps.mock.calls.every(([ids]) => ids.length === 0)).toBe(true);
  chooseDropdownValue(picker(), "a");
  expect(data.steps).toHaveBeenLastCalledWith(["choose"]);
  await reply(0);
  expect(v.getByTestId("step-node-llm")).toBeInTheDocument();
  expect(v.queryByTestId("step-node-start")).toBeNull();
  fireEvent.click(partEl(v, machineId("stub", "out", "a", "b"))!);
  await reply(1);
  expect(v.getByTestId("step-node-start")).toBeInTheDocument();
  chooseDropdownValue(picker(), "");
  expect(scene(v)).toBeNull();
  expect(data.steps).toHaveBeenLastCalledWith([]);
  chooseDropdownValue(picker(), "outside");
  expect(data.steps).toHaveBeenLastCalledWith(["outside-route"]);
  act(() => resetProjectScopedStores());
  await reply(2);
  expect(transport.requests).toHaveLength(3);
  expect(scene(v)).toBeNull();
  expect(picker()).toHaveTextContent("Choose a workflow");
  expect(data.steps).toHaveBeenLastCalledWith([]);
});

it("restores the scoped Flow camera after Board, including pending worker navigation", async () => {
  const v = render(<WorkflowAtlas />);
  await reply(0);
  const camera = () =>
    v.container.querySelector<HTMLElement>(".uv-machine-scene")!.style
      .transform;
  fireEvent.click(v.getByRole("button", { name: "Zoom in" }));
  const saved = camera();
  for (let round = 0; round < 2; round++) {
    fireEvent.click(v.getByRole("radio", { name: "Board" }));
    expect(scene(v)).toBeNull();
    fireEvent.click(v.getByRole("radio", { name: "Flow" }));
    expect(scene(v)).toBeNull();
    await reply(transport.requests.length - 1);
    expect(camera()).toBe(saved);
    expect(v.container.querySelector(".morphing")).toBeNull();
  }
  input = structuredClone(input);
  input.summary.workflows[0].name = "topology changed";
  v.rerender(<WorkflowAtlas />);
  const stale = transport.requests.length - 1;
  fireEvent.click(v.getByRole("radio", { name: "Board" }));
  fireEvent.click(v.getByRole("radio", { name: "Flow" }));
  await reply(stale);
  expect(scene(v)).toBeNull();
  await reply(transport.requests.length - 1);
  expect(camera()).toBe(saved);
});

it("retains each scope's search, recent factory and selection across the default navigation cycle", async () => {
  act(() => useFactoryFilterStore.getState().reset());
  const v = render(<WorkflowAtlas />);
  fireEvent.change(v.getByPlaceholderText("Find a factory or workflow…"), {
    target: { value: "factory" },
  });
  fireEvent.click(v.getByRole("button", { name: /^factory/ }));
  const stepSearch = () => v.getByPlaceholderText("Find a step or workflow…");
  expect(stepSearch()).toHaveValue("");
  fireEvent.change(stepSearch(), { target: { value: "b" } });
  await showSteps(v, "b");
  // Enter on a step (nothing below it) inspects it.
  fireEvent.keyDown(partEl(v, machineId("step", "b", "start"))!, {
    key: "Enter",
  });
  fireEvent.click(v.getByRole("radio", { name: "Board" }));
  fireEvent.click(v.getByRole("radio", { name: "Flow" }));
  fireEvent.click(v.getByRole("button", { name: "Factories" }));
  expect(v.getByPlaceholderText("Find a factory or workflow…")).toHaveValue(
    "factory"
  );
  expect(useEntityPanelStore.getState().selection).toMatchObject({
    type: "step",
    workflowId: "b",
    stepId: "start",
  });
  expect(useFactoryFilterStore.getState().lastFactoryName).toBe("factory");
  fireEvent.click(v.getByRole("button", { name: /^factory/ }));
  expect(stepSearch()).toHaveValue("b");
  act(() => resetProjectScopedStores());
  expect(v.getByPlaceholderText("Find a factory or workflow…")).toHaveValue("");
  expect(useEntityPanelStore.getState().selection).toBeNull();
});

it.each([null, "empty-factory"])(
  "preserves empty workflow stations in scope %s and retires removed factories",
  async (factory) => {
    input.summary.workflows.push({
      ...workflow("unconfigured"),
      factory_name: factory,
    });
    act(() =>
      useFactoryFilterStore
        .getState()
        .setFactoryName(factory ?? NO_FACTORY_SCOPE)
    );
    const v = render(<WorkflowAtlas />);
    await reply(0);
    expect(
      v.container.querySelector(
        `[data-scene-part="${machineId("workflow", "unconfigured")}"]`
      )
    ).not.toBeNull();
    // The empty workflow and the "Starts here" marker leading into it.
    expect(v.container.querySelectorAll("[data-scene-part]")).toHaveLength(2);
    input = structuredClone(input);
    input.summary.workflows = input.summary.workflows.filter(
      (w) => w.id !== "unconfigured"
    );
    v.rerender(<WorkflowAtlas />);
    expect(useFactoryFilterStore.getState().factoryName).toBeNull();
    expect(v.container.querySelectorAll("[data-scene-part]")).toHaveLength(0);
    expect(transport.requests).toHaveLength(1);
    expect(v.getByLabelText("Starting workflow")).toBeInTheDocument();
    expect(
      v.container.querySelector(
        `[data-scene-part="${machineId("workflow", "unconfigured")}"]`
      )
    ).toBeNull();
  }
);

it.each([false, true])(
  "keeps automatic camera fitting across remounts (exit while pending: %s)",
  async (pendingExit) => {
    let width = 1200;
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockImplementation(
      () => width
    );
    const observers = new Map<Element, ResizeObserverCallback>();
    vi.spyOn(globalThis, "ResizeObserver").mockImplementation(function (
      callback: ResizeObserverCallback
    ) {
      return {
        observe(target: Element) {
          observers.set(target, callback);
        },
        unobserve(target: Element) {
          observers.delete(target);
        },
        disconnect() {},
      };
    });
    const v = render(<WorkflowAtlas />);
    const camera = () =>
      v.container.querySelector<HTMLElement>(".uv-machine-scene")!.style
        .transform;
    const expectedFit = () => {
      const diagram = scene(v)!;
      const dw = Number(diagram.getAttribute("width"));
      const dh = Number(diagram.getAttribute("height"));
      const scale = Math.max(
        0.04,
        Math.min(2.4, (width - 220) / dw, (800 - 220) / dh)
      );
      return `translate(${(width - dw * scale) / 2}px,${(800 - dh * scale) / 2}px) scale(${scale})`;
    };
    if (!pendingExit) {
      await reply(0);
      expect(camera()).toBe(expectedFit());
    }
    fireEvent.click(v.getByRole("radio", { name: "Board" }));
    if (pendingExit) await reply(0);
    width = 900;
    fireEvent.click(v.getByRole("radio", { name: "Flow" }));
    await reply(1);
    expect(camera()).toBe(expectedFit());
    for (const nextWidth of [680, 1400, 1000]) {
      width = nextWidth;
      const canvas = v.container.querySelector(".uv-machine-canvas")!;
      act(() => observers.get(canvas)!([], {} as ResizeObserver));
      expect(camera()).toBe(expectedFit());
    }
    // Explicit Fit relinquishes manual ownership; it must not leave a saved
    // manual snapshot that suppresses fitting on the next view mount.
    fireEvent.click(v.getByRole("button", { name: "Zoom in" }));
    fireEvent.click(v.getByRole("button", { name: "Fit to view" }));
    fireEvent.click(v.getByRole("radio", { name: "Board" }));
    width = 780;
    fireEvent.click(v.getByRole("radio", { name: "Flow" }));
    await reply(2);
    expect(camera()).toBe(expectedFit());
  }
);

it("starts no worker on the factories page, even during search", () => {
  act(() => useFactoryFilterStore.getState().reset());
  const v = render(<WorkflowAtlas />);
  const search = v.getByPlaceholderText("Find a factory or workflow…");
  for (const query of ["f", "fa", "factory", "missing", ""]) {
    fireEvent.change(search, { target: { value: query } });
    expect(transport.requests).toHaveLength(0);
  }
  expect(v.getByTestId("factories-page")).toBeInTheDocument();
  expect(v.container.querySelectorAll("[data-scene-part]")).toHaveLength(0);
});

it("lists the factory's workflows and steps and traces them in both directions", async () => {
  const v = render(<WorkflowAtlas />);
  const index = () => v.getByTestId("atlas-workflow-index");
  const rows = () =>
    [...index().querySelectorAll(".factory-index-name")].map(
      (el) => el.textContent
    );
  const traced = (id: string) =>
    v.container
      .querySelector(`[data-scene-part="${id}"]`)!
      .hasAttribute("data-traced");

  await reply(0);
  await waitFor(() => expect(scene(v)).not.toBeNull());
  expect(index()).toHaveAccessibleName("Workflows");
  // Each workflow, in handoff order from where work starts, with its steps.
  expect(rows().slice(0, 3)).toEqual(["a", "llm", "typed"]);
  expect(rows()).toEqual(
    expect.arrayContaining(["b", "start", "end", "empty"])
  );
  // While a workflow is a station, its rows point at the station.
  fireEvent.mouseEnter(v.getByTestId("atlas-step-row-choose"));
  expect(traced(machineId("workflow", "a"))).toBe(true);
  fireEvent.mouseLeave(v.getByTestId("atlas-step-row-choose"));

  await showSteps(v, "a", "b");
  const other = partEl(v, machineId("step", "b", "end"))!;
  fireEvent.focus(other);
  expect(v.getByTestId("atlas-step-row-end")).toHaveClass("is-hot");
  fireEvent.blur(other);
  fireEvent.mouseEnter(v.getByTestId("atlas-step-row-choose"));
  expect(traced(machineId("step", "a", "choose"))).toBe(true);

  // A step row inspects the step.
  fireEvent.click(v.getByTestId("atlas-step-row-choose"));
  expect(useEntityPanelStore.getState().selection).toMatchObject({
    type: "step",
    stepId: "choose",
    workflowId: "a",
  });
}, 30_000);
