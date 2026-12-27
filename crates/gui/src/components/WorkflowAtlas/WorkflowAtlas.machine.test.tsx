import { act } from "@testing-library/react";
import { localServerRpcResult } from "../../localServerClient";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { PipelineStep, PipelineSummary } from "../../bindings";
import { useUIStore } from "../../stores/uiStore";
import { fireEvent, render, screen, waitFor } from "../../test/test-utils";
import { step, workflow } from "./adapter/machineFlow.fixture";
import { WorkflowAtlas } from "./WorkflowAtlas";

vi.mock("../../localServerClient", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
vi.mock("./RunConsole", () => ({ RunConsole: () => null }));
vi.mock("../KanbanBoard", () => ({
  KanbanBoard: ({ factoryName }: { factoryName: unknown }) => (
    <div data-testid="kanban-board-stub">{typeof factoryName === "string" ? factoryName : "none"}</div>
  ),
}));

const mockSummary = vi.fn<() => { summary: PipelineSummary | null; isLoading: boolean; error: string | null }>();
vi.mock("../../hooks/usePipelineSummary", () => ({
  usePipelineSummary: () => mockSummary(),
}));

const workerSpy = vi.hoisted(() => {
  const requests: unknown[] = [];
  const layout = { ready: Promise.resolve(), refine: Promise.resolve(), fail: false };
  class MockWorker {
    onmessage: ((e: { data: unknown }) => void) | null = null;
    onerror: ((e: unknown) => void) | null = null;
    terminate() { /* noop */ }
    postMessage(req: { id: number; flow: unknown; composite?: boolean }) {
      requests.push(req);
      void (async () => {
        await layout.ready;
        const { layoutFlow } = await import("../MachineDiagram/flow/layout");
        const { layoutFlowComposite } = await import("../MachineDiagram/flow/composite");
        const flow = req.flow as Parameters<typeof layoutFlow>[0];
        const placed = req.composite
          ? await layoutFlowComposite(flow, {
              cache: false,
              onDraft: (draft) => {
                this.onmessage?.({ data: { id: req.id, draft } });
              },
            })
          : await layoutFlow(flow);

        await layout.refine;
        const reply = layout.fail ? { error: "routing failed" } : { layout: placed };
        this.onmessage?.({ data: { id: req.id, ...reply } });
      })();
    }
  }
  vi.stubGlobal("Worker", MockWorker);
  return { requests, layout };
});

function makeFactorySummary({
  alphaSteps = [step("plan", "llm_inference", 0), step("done", "finish", 1)],
  betaFactory = "Delivery",
}: { alphaSteps?: PipelineStep[]; betaFactory?: string | null } = {}): PipelineSummary {
  const a = { ...workflow("a", alphaSteps), name: "Alpha", factory_name: "Delivery" };
  const b = { ...workflow("b", [step("ship", "finish", 0)]), name: "Beta", factory_name: betaFactory };
  a.transitions = [{ id: "ab", from_workflow_id: "a", to_workflow_id: "b", target_step_id: "ship", label: "next" }];
  return { workflows: [a, b] };
}

beforeEach(() => {
  vi.restoreAllMocks();
  workerSpy.requests.length = 0;
  workerSpy.layout.ready = Promise.resolve();
  workerSpy.layout.refine = Promise.resolve();
  workerSpy.layout.fail = false;
  useUIStore.getState().resetPanelLayout();
  useUIStore.getState().resetEntityPanel();
  useUIStore.getState().setFactoryName(null);
  vi.mocked(localServerRpcResult).mockResolvedValue({ status: "ok", data: null });
  mockSummary.mockReturnValue({ summary: makeFactorySummary(), isLoading: false, error: null });
});

describe("WorkflowAtlas machine integration", () => {
  it("starts no layout worker on the factories page and lays out once a factory opens", async () => {
    render(<WorkflowAtlas />);
    expect(screen.getByTestId("factories-page")).toBeInTheDocument();
    expect(workerSpy.requests).toHaveLength(0);

    fireEvent.click(screen.getByRole("button", { name: /Delivery/ }));
    await waitFor(() => {
      expect(screen.getByTestId("workflow-region-Alpha")).toBeInTheDocument();
      expect(screen.getByTestId("workflow-region-Beta")).toBeInTheDocument();
    });
    expect(workerSpy.requests.length).toBeGreaterThan(0);
  });

  it.each([true, false])("preserves the draft interaction when refinement fails=%s", async (fail) => {
    let finish: () => void = () => undefined;
    workerSpy.layout.fail = fail;
    workerSpy.layout.refine = new Promise((resolve) => { finish = resolve; });

    render(<WorkflowAtlas />);
    fireEvent.click(screen.getByRole("button", { name: /Delivery/ }));
    const node = await screen.findByTestId("step-node-plan");
    fireEvent.click(screen.getByTestId("atlas-step-row-plan"));
    fireEvent.click(screen.getByTestId("atlas-workflow-row-Beta"));

    const camera = () =>
      screen.getByTestId("atlas-graph").querySelector<HTMLElement>(".uv-machine-scene")?.style.transform;
    const before = camera();
    expect(before).toBeTruthy();

    await act(async () => {
      finish();
      await workerSpy.layout.refine;
    });

    expect(screen.getByTestId("step-node-plan")).toBe(node);
    expect(camera()).toBe(before);
    expect(useUIStore.getState().project.selection).toMatchObject({ type: "step", stepId: "plan" });
    expect(screen.queryByText(/simplified layout/)).toBeNull();
  });

  it("opens a step from the index and retains per-scope search", async () => {
    render(<WorkflowAtlas />);
    const rootSearch = screen.getByPlaceholderText("Find a factory or workflow…");
    fireEvent.change(rootSearch, { target: { value: "Del" } });

    fireEvent.click(screen.getByRole("button", { name: /Delivery/ }));
    await waitFor(() => { expect(screen.getByTestId("workflow-region-Alpha")).toBeInTheDocument(); });

    const flowSearch = screen.getByPlaceholderText("Find a step or workflow…");
    expect(flowSearch).toHaveValue("");
    fireEvent.change(flowSearch, { target: { value: "plan" } });

    fireEvent.click(screen.getByTestId("atlas-step-row-plan"));
    expect(useUIStore.getState().project.selection).toMatchObject({ type: "step", workflowId: "a", stepId: "plan" });

    fireEvent.click(screen.getByRole("button", { name: "Factories" }));
    expect(screen.getByPlaceholderText("Find a factory or workflow…")).toHaveValue("Del");
  });

  it("draws every step on opening and centres a workflow from the index", async () => {
    render(<WorkflowAtlas />);
    fireEvent.click(screen.getByRole("button", { name: /Delivery/ }));

    await waitFor(() => { expect(screen.getByTestId("step-node-plan")).toBeInTheDocument(); });
    expect(screen.getByTestId("step-node-done")).toBeInTheDocument();
    expect(screen.getByTestId("step-node-ship")).toBeInTheDocument();

    const scene = screen.getByTestId("atlas-graph").querySelector<HTMLElement>(".uv-machine-scene");
    const canvas = screen.getByTestId("atlas-graph");
    Object.defineProperty(canvas, "clientWidth", { value: 1200 });
    Object.defineProperty(canvas, "clientHeight", { value: 800 });

    fireEvent.click(screen.getByTestId("atlas-workflow-row-Alpha"));
    const onAlpha = scene?.style.transform;
    fireEvent.click(screen.getByTestId("atlas-workflow-row-Beta"));

    expect(scene?.style.transform).not.toBe(onAlpha);
    expect(useUIStore.getState().project.selection).toBeNull();
  });

  it("centres a workflow picked during the layout as if it had been picked after", async () => {
    const uncachedSteps = [step("draft", "llm_inference", 0), step("check", "execute", 1), step("done", "finish", 2)];
    mockSummary.mockReturnValue({
      summary: makeFactorySummary({ alphaSteps: uncachedSteps }), isLoading: false, error: null,
    });
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(1200);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(800);
    const camera = () =>
      screen.getByTestId("atlas-graph").querySelector<HTMLElement>(".uv-machine-scene")?.style.transform;

    let finishLayout: () => void = () => undefined;
    workerSpy.layout.ready = new Promise((resolve) => { finishLayout = resolve; });

    useUIStore.getState().setFactoryName("Delivery");
    render(<WorkflowAtlas />);
    fireEvent.click(await screen.findByTestId("atlas-workflow-row-Beta"));
    expect(screen.getByRole("status")).toHaveTextContent("Laying out factory flow…");

    finishLayout();
    await waitFor(() => { expect(screen.getByTestId("step-node-ship")).toBeInTheDocument(); });
    const pickedDuring = camera();

    fireEvent.click(screen.getByRole("button", { name: /fit/i }));
    expect(camera()).not.toBe(pickedDuring);

    fireEvent.click(screen.getByTestId("atlas-workflow-row-Beta"));
    expect(camera()).toBe(pickedDuring);
  });

  it("shows the same whole graph from Fit wherever the camera was", async () => {
    vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(1200);
    vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(500);
    const camera = () =>
      screen.getByTestId("atlas-graph").querySelector<HTMLElement>(".uv-machine-scene")?.style.transform;
    const fit = () => { fireEvent.click(screen.getByRole("button", { name: /fit/i })); };

    useUIStore.getState().setFactoryName("Delivery");
    render(<WorkflowAtlas />);
    await waitFor(() => { expect(screen.getByTestId("step-node-ship")).toBeInTheDocument(); });
    const opened = camera();

    fit();
    const whole = camera();
    expect(whole).not.toBe(opened);

    fireEvent.click(screen.getByTestId("atlas-workflow-row-Beta"));
    expect(camera()).not.toBe(whole);

    fit();
    expect(camera()).toBe(whole);
  });

  it("draws the factory before route configs arrive", async () => {
    const summary = makeFactorySummary({ alphaSteps: [step("choose", "route", 0), step("pick", "route", 1)] });
    mockSummary.mockReturnValue({ summary, isLoading: false, error: null });

    const settle = new Map<string, (value: unknown) => void>();
    vi.mocked(localServerRpcResult).mockImplementation((op, args) =>
      op === "get_step"
        ? new Promise((resolve) => {
            settle.set((args as { step_id: string }).step_id, (value) => {
              resolve({ status: "ok", data: value });
            });
          })
        : Promise.resolve({ status: "ok", data: null }),
    );

    render(<WorkflowAtlas />);
    fireEvent.click(screen.getByRole("button", { name: /Delivery/ }));
    await waitFor(() => { expect(settle.size).toBe(2); });

    settle.get("choose")?.({ id: "choose", step_type: "route", config: null });
    await waitFor(() => { expect(screen.getByTestId("step-node-choose")).toBeInTheDocument(); });
    expect(workerSpy.requests).toHaveLength(1);

    settle.get("pick")?.({ id: "pick", step_type: "route", config: null });
    await waitFor(() => { expect(screen.getByTestId("step-node-pick")).toBeInTheDocument(); });
    expect(workerSpy.requests).toHaveLength(1);
  });

  it.each([
    { factory: "Shipping", heading: "Shipping", drawn: ["Beta", "Gamma"] },
    { factory: null, heading: "Beta", drawn: ["Beta"] },
  ])("follows a stub to the workflow's own scope ($heading)", async ({ factory, heading, drawn }) => {
    const { workflows } = makeFactorySummary({ betaFactory: factory });
    const gamma = { ...workflow("c", [step("bill", "finish", 0)]), name: "Gamma", factory_name: factory };
    mockSummary.mockReturnValue({
      summary: { workflows: [...workflows, gamma] }, isLoading: false, error: null,
    });

    useUIStore.getState().setFactoryName("Delivery");
    render(<WorkflowAtlas />);
    fireEvent.click(await screen.findByRole("button", { name: /Handoff to Beta/ }));

    expect(await screen.findByRole("heading", { level: 1, name: heading })).toBeInTheDocument();
    await waitFor(() => { expect(screen.getAllByTestId(/^workflow-region-/)).toHaveLength(drawn.length); });
    for (const name of drawn) expect(screen.getByTestId(`workflow-region-${name}`)).toBeInTheDocument();
    expect(useUIStore.getState().project.selection).toMatchObject({ type: "workflow", workflowId: "b" });
  });

  it("retires a removed factory back to the factories page", async () => {
    useUIStore.getState().setFactoryName("Delivery");
    const { rerender } = render(<WorkflowAtlas />);
    await waitFor(() => { expect(screen.getByTestId("atlas-graph")).toBeInTheDocument(); });

    mockSummary.mockReturnValue({ summary: { workflows: [] }, isLoading: false, error: null });
    rerender(<WorkflowAtlas />);
    await waitFor(() => { expect(screen.getByText("No workflows configured")).toBeInTheDocument(); });
  });
});
