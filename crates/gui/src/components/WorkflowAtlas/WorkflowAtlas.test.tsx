import {
  act,
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "../../test/test-utils";
import { invoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  PipelineStep,
  PipelineSummary,
  PipelineWorkflow,
} from "../../bindings";
import { usePanelLayoutStore } from "../../stores/panelLayoutStore";
import { useEntityPanelStore } from "../../stores/entityPanelStore";
import { useFactoryFilterStore } from "../../stores/factoryFilterStore";
import { GlobalEntityPanelHost } from "../GlobalEntityPanelHost";
import { WorkflowAtlas } from "./WorkflowAtlas";
import { chooseDropdownValue } from "../../test/dropdown";

/* ── mocks ─────────────────────────────────────────────────────────
   The canvas renders through the real shared machine-flow compiler and layout
   (jsdom exercises the layout client's documented non-browser fallback).
   `usePipelineSummary` is mocked per-test to drive loading / empty / error /
   ready states. */

// The Run Console owns its own task feed (listReady + realtime events) and is
// covered by RunConsole.test.tsx. Stub it here so the atlas-canvas tests don't
// have to stand up the Tauri command/event plumbing it needs.
vi.mock("./RunConsole", () => ({ RunConsole: () => null }));

// The board's own data flow is covered by KanbanBoard tests; here it only
// needs to show which factory scope the Atlas hands it.
vi.mock("../KanbanBoard", () => ({
  KanbanBoard: ({ factoryName }: { factoryName: unknown }) => (
    <div data-testid="kanban-board-stub">
      {typeof factoryName === "string" ? factoryName : "no-factory"}
    </div>
  ),
}));

const mockSummary = vi.fn();
vi.mock("../../hooks/usePipelineSummary", () => ({
  usePipelineSummary: () => mockSummary(),
}));

beforeEach(() => {
  usePanelLayoutStore.getState().reset();
  useEntityPanelStore.getState().reset();
  useFactoryFilterStore.getState().setFactoryName("Factory A");
  vi.mocked(invoke).mockResolvedValue(null);
});

/* ── fixtures ──────────────────────────────────────────────────── */

function makeStep(
  id: string,
  workflowId: string,
  order: number,
  overrides: Partial<PipelineStep> = {}
): PipelineStep {
  return {
    id,
    name: id,
    workflow_id: workflowId,
    goal: null,
    step_order: order,
    step_type: "llm_inference",
    transitions_to: [],
    transition_sessions: {},
    task_counts: { epic: 0, ticket: 0, task: 0 },
    pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 },
    active_count: 0,
    ...overrides,
  };
}

function makeWorkflow(
  id: string,
  steps: PipelineStep[],
  overrides: Partial<PipelineWorkflow> = {}
): PipelineWorkflow {
  return {
    id,
    name: id,
    description: null,
    initial_step_id: steps[0]?.id ?? null,
    kanban_column: null,
    is_default: false,
    display_order: 0,
    workflow_steps: steps,
    transitions: [],
    ...overrides,
    factory_name:
      overrides.factory_name !== undefined
        ? overrides.factory_name
        : "Factory A",
  };
}

const FIXTURE: PipelineSummary = {
  workflows: [
    makeWorkflow(
      "wf-build",
      [
        makeStep("s1", "wf-build", 0, { name: "Plan" }),
        makeStep("s2", "wf-build", 1, {
          name: "Execute",
          transitions_to: ["s1"], // backward → loop edge
        }),
        makeStep("s3", "wf-build", 2, { name: "Ship", step_type: "finish" }),
      ],
      {
        name: "Build",
        description: "Build pipeline",
        kanban_column: "Dev",
        factory_name: "Factory A",
      }
    ),
    makeWorkflow(
      "wf-review",
      [makeStep("r1", "wf-review", 0, { name: "Approve" })],
      {
        name: "Review",
        kanban_column: "QA",
        factory_name: "Factory B",
        // active runs → running pill
        workflow_steps: [
          makeStep("r1", "wf-review", 0, {
            name: "Approve",
            pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 2 },
          }),
        ],
      }
    ),
  ],
};

const ALL_IN_FACTORY_FIXTURE: PipelineSummary = {
  workflows: FIXTURE.workflows.map((workflow) => ({
    ...workflow,
    factory_name: "Factory A",
  })),
};

const OVERVIEW_FIXTURE: PipelineSummary = {
  workflows: [
    makeWorkflow("wf-build", FIXTURE.workflows[0].workflow_steps, {
      name: "Build",
      description: "Build pipeline",
      kanban_column: "Dev",
      factory_name: "Factory A",
      transitions: [
        {
          id: "transition-build-review",
          from_workflow_id: "wf-build",
          to_workflow_id: "wf-review",
          target_step_id: "r1",
          label: "ready for review",
        },
        {
          id: "transition-build-pack",
          from_workflow_id: "wf-build",
          to_workflow_id: "wf-pack",
          target_step_id: "p1",
          label: "direct pack",
        },
      ],
    }),
    makeWorkflow(
      "wf-unnamed",
      [makeStep("n1", "wf-unnamed", 0, { name: "Intake" })],
      { name: "", factory_name: "Factory A", display_order: 1 }
    ),
    makeWorkflow(
      "wf-review",
      [makeStep("r1", "wf-review", 0, { name: "Approve" })],
      {
        name: "Review",
        kanban_column: "QA",
        factory_name: "Factory B",
        display_order: 2,
        transitions: [
          {
            id: "transition-review-pack",
            from_workflow_id: "wf-review",
            to_workflow_id: "wf-pack",
            target_step_id: "p1",
            label: "approved",
          },
          {
            id: "transition-review-ship",
            from_workflow_id: "wf-review",
            to_workflow_id: "wf-ship",
            target_step_id: "s1",
            label: "ship from B",
          },
        ],
      }
    ),
    makeWorkflow("wf-pack", [makeStep("p1", "wf-pack", 0, { name: "Pack" })], {
      name: "Pack",
      kanban_column: "QA",
      factory_name: "Factory B",
      display_order: 3,
      transitions: [
        {
          id: "transition-pack-ship",
          from_workflow_id: "wf-pack",
          to_workflow_id: "wf-ship",
          target_step_id: "s1",
          label: "packed",
        },
      ],
    }),
    makeWorkflow(
      "wf-ship",
      [makeStep("s1", "wf-ship", 0, { name: "Ship", step_type: "finish" })],
      { name: "Ship", factory_name: "Factory C", display_order: 4 }
    ),
    makeWorkflow(
      "wf-unclassified",
      [makeStep("u1", "wf-unclassified", 0, { name: "Unclassified" })],
      {
        name: "Unclassified",
        factory_name: null,
        display_order: 5,
        transitions: [
          {
            id: "transition-unclassified-build",
            from_workflow_id: "wf-unclassified",
            to_workflow_id: "wf-build",
            target_step_id: "s1",
            label: "classified",
          },
        ],
      }
    ),
  ],
};

/** Open a factory the way the root page offers it: from its card. */
function openFactoryCard(name: string) {
  fireEvent.click(
    within(screen.getByTestId(`factory-card-${name}`)).getByRole("button", {
      name: new RegExp(`^${name}`),
    })
  );
}

afterEach(() => {
  vi.clearAllMocks();
  useEntityPanelStore.getState().reset();
  useFactoryFilterStore.getState().reset();
});

function renderAtlasWithEntityHost() {
  return render(
    <>
      <WorkflowAtlas />
      <GlobalEntityPanelHost />
    </>
  );
}

/** Workflow names drawn as region headers (step level) on the canvas. */
function regionNames(): string[] {
  return Array.from(document.querySelectorAll("[data-region-header]")).map(
    (header) => (header.getAttribute("aria-label") ?? "").split(". ")[0]
  );
}

/** Workflow names drawn as stations (collapsed) on the factory canvas. */
function stationNames(): string[] {
  return Array.from(
    document.querySelectorAll<HTMLElement>('[data-testid^="workflow-station-"]')
  ).map((station) => station.dataset.testid!.slice("workflow-station-".length));
}

function findStepCanvas() {
  return screen.findByLabelText("Workflow step graph");
}

function findFactoryCanvas() {
  return screen.findByLabelText("Factory flow");
}

/** Shows or hides a workflow's steps from the list beside the canvas. */
function toggleSteps(name: string) {
  fireEvent.click(screen.getByTestId(`atlas-workflow-row-${name}`));
}

/** The interactive part inside a station or stub, by test id. */
function partByTestId(testId: string): Element {
  return screen.getByTestId(testId).querySelector("[data-part-id]")!;
}

/* ── tests ─────────────────────────────────────────────────────── */

describe("WorkflowAtlas", () => {
  it("shows the loading state before the summary resolves", () => {
    mockSummary.mockReturnValue({
      summary: null,
      isLoading: true,
      error: null,
    });
    renderAtlasWithEntityHost();
    expect(screen.getByText(/loading workflows/i)).toBeInTheDocument();
  });

  it("renders the empty state when there are no workflows", async () => {
    mockSummary.mockReturnValue({
      summary: { workflows: [] },
      isLoading: false,
      error: null,
    });
    render(<WorkflowAtlas />);
    expect(
      await screen.findByText(/no workflows configured/i)
    ).toBeInTheDocument();
  });

  it("starts without the retired legacy Graph toggle or renderer", async () => {
    mockSummary.mockReturnValue({
      summary: ALL_IN_FACTORY_FIXTURE,
      isLoading: false,
      error: null,
    });
    // A clean default launch: no stored experimental setting is consulted.
    window.localStorage.clear();
    render(<WorkflowAtlas />);
    expect(await findFactoryCanvas()).toBeInTheDocument();
    expect(
      screen.queryByRole("radio", { name: "Graph" })
    ).not.toBeInTheDocument();
    expect(
      screen.queryByRole("radio", { name: "Map" })
    ).not.toBeInTheDocument();
    expect(document.querySelector(".ag-step")).toBeNull();
    expect(document.querySelector(".ag-wf-name")).toBeNull();
    expect(document.querySelector(".ag-edges")).toBeNull();
    expect(document.querySelector(".morphing")).toBeNull();
  });

  it("lists factory cards at the root without view toggles or layout work", async () => {
    useFactoryFilterStore.getState().reset();
    mockSummary.mockReturnValue({
      summary: OVERVIEW_FIXTURE,
      isLoading: false,
      error: null,
    });

    render(<WorkflowAtlas />);

    expect(
      screen.getByRole("heading", { level: 1, name: "Workflow factories" })
    ).toBeInTheDocument();
    expect(screen.queryByRole("radiogroup")).not.toBeInTheDocument();
    expect(screen.queryByRole("radio")).not.toBeInTheDocument();
    expect(regionNames()).toHaveLength(0);
    expect(document.querySelector("[data-scene-part]")).toBeNull();
    expect(document.querySelector(".uv-board")).toBeNull();
    // The cards are the factory picker, so the header has none.
    expect(
      screen.queryByLabelText("Filter by factory")
    ).not.toBeInTheDocument();
    expect(
      screen.getByPlaceholderText("Find a factory or workflow…")
    ).toBeInTheDocument();
    // The legend names only the step types the strips use, in plain words.
    expect(
      Array.from(
        screen.getByLabelText("Step types").querySelectorAll(".lg-item")
      ).map((item) => item.textContent)
    ).toEqual(["AI step", "Finish"]);
    const texts = (parent: Element | null) =>
      Array.from(parent!.children).map((child) => child.textContent);
    expect(texts(document.querySelector(".uv-factories-totals"))).toEqual([
      "4 factories",
      "6 workflows",
      "0 items",
      "0 active",
    ]);
    expect(
      screen.getAllByTestId(/factory-card-/).map((card) => card.dataset.testid)
    ).toEqual([
      "factory-card-Factory A",
      "factory-card-Factory B",
      "factory-card-Factory C",
      "factory-card-No Factory",
    ]);

    // Each workflow row: its name, a step strip coloured by step type and
    // named per square, and a count of the workflows it hands work to.
    const factoryA = screen.getByTestId("factory-card-Factory A");
    expect(
      texts(
        within(factoryA)
          .getByRole("button", { name: /^Factory A/ })
          .querySelector(".uv-factories-meta")
      )
    ).toEqual(["2 workflows", "0 items", "0 active"]);
    const build = within(factoryA)
      .getByRole("button", { name: "Build" })
      .closest("li")!;
    const strip = within(build).getByRole("img", { name: /^3 steps: / });
    expect(
      Array.from(strip.children).map((square) => square.className)
    ).toEqual(["k-llm", "k-llm", "k-finish"]);
    expect(
      Array.from(strip.children).map((square) => square.getAttribute("title"))
    ).toEqual([
      "1 · Plan · AI step",
      "2 · Execute · AI step",
      "3 · Ship · Finish",
    ]);
    expect(
      within(build).getByRole("img", { name: "Hands off to Review, Pack" })
    ).toHaveTextContent("→ 2");
    expect(
      within(factoryA).getByRole("button", { name: "Unnamed workflow" })
    ).toBeInTheDocument();

    // Links that leave a factory are summarised once per card, and each
    // named factory opens that factory.
    const links = (name: string) =>
      screen
        .getByTestId(`factory-card-${name}`)
        .querySelector(".uv-factories-links")?.textContent ?? null;
    expect(links("Factory A")).toBe("Feeds Factory BFed by No Factory");
    expect(links("Factory B")).toBe("Feeds Factory CFed by Factory A");
    expect(links("Factory C")).toBe("Fed by Factory B");
    expect(links("No Factory")).toBe("Feeds Factory A");
  });

  it("caps long step strips with the remaining count", () => {
    useFactoryFilterStore.getState().reset();
    const steps = Array.from({ length: 20 }, (_, i) =>
      makeStep(`l${i}`, "wf-long", i)
    );
    mockSummary.mockReturnValue({
      summary: {
        workflows: [makeWorkflow("wf-long", steps, { name: "Long" })],
      },
      isLoading: false,
      error: null,
    });

    render(<WorkflowAtlas />);

    const strip = screen.getByRole("img", { name: /^20 steps: / });
    expect(strip.querySelectorAll("span")).toHaveLength(14);
    expect(strip).toHaveTextContent("+6");
  });

  it("opens a factory or a single workflow from the factories page", async () => {
    useFactoryFilterStore.getState().reset();
    mockSummary.mockReturnValue({
      summary: OVERVIEW_FIXTURE,
      isLoading: false,
      error: null,
    });

    render(<WorkflowAtlas />);

    fireEvent.click(
      within(screen.getByTestId("factory-card-Factory A")).getByRole("button", {
        name: /^Factory A/,
      })
    );
    await waitFor(() =>
      expect(stationNames().sort()).toEqual(["Build", "Unnamed workflow"])
    );
    expect(screen.queryByTestId("factories-page")).not.toBeInTheDocument();
    // The page is titled by the factory; the breadcrumb leads back out.
    expect(
      screen.getByRole("heading", { level: 1, name: "Factory A" })
    ).toBeInTheDocument();
    expect(
      screen.getAllByRole("radio").map((radio) => radio.textContent)
    ).toEqual(["Flow", "Board"]);
    // Views belong inside a factory; switching view is kept on the next open.
    fireEvent.click(screen.getByRole("radio", { name: "Board" }));

    fireEvent.click(screen.getByRole("button", { name: "Factories" }));
    const factoryA = await screen.findByTestId("factory-card-Factory A");
    expect(factoryA).toHaveClass("is-recent");
    expect(factoryA).toHaveTextContent("last opened");
    expect(screen.getByTestId("factory-card-Factory B")).not.toHaveTextContent(
      "last opened"
    );

    fireEvent.click(
      within(screen.getByTestId("factory-card-Factory B")).getByRole("button", {
        name: /^Factory B/,
      })
    );
    expect(screen.getByRole("radio", { name: "Board" })).toHaveAttribute(
      "aria-checked",
      "true"
    );
    fireEvent.click(screen.getByRole("button", { name: "Factories" }));

    // A workflow name opens that workflow alone, at step level, no toggle.
    fireEvent.click(
      within(screen.getByTestId("factory-card-Factory B")).getByRole("button", {
        name: "Review",
      })
    );
    await waitFor(() => expect(regionNames()).toEqual(["Review"]));
    expect(await findStepCanvas()).toBeInTheDocument();
    expect(stationNames()).toEqual([]);
    expect(
      screen.getByRole("heading", { level: 1, name: "Review" })
    ).toBeInTheDocument();
    expect(screen.queryByRole("radio")).not.toBeInTheDocument();
    expect(
      screen.getByRole("navigation", { name: "Breadcrumb" })
    ).toHaveTextContent("Factories/Review");

    fireEvent.click(screen.getByRole("button", { name: "Factories" }));
    expect(regionNames()).toHaveLength(0);
    chooseDropdownValue(screen.getByLabelText("Starting workflow"), "wf-pack");
    await waitFor(() => expect(regionNames()).toEqual(["Pack"]));
  });

  it("filters factory cards by factory or workflow name", async () => {
    useFactoryFilterStore.getState().reset();
    mockSummary.mockReturnValue({
      summary: OVERVIEW_FIXTURE,
      isLoading: false,
      error: null,
    });

    render(<WorkflowAtlas />);
    const search = screen.getByPlaceholderText("Find a factory or workflow…");
    const cards = () =>
      screen
        .queryAllByTestId(/factory-card-/)
        .map((card) => card.dataset.testid);

    // A workflow match keeps only the matching rows of its factory.
    fireEvent.change(search, { target: { value: "pack" } });
    expect(cards()).toEqual(["factory-card-Factory B"]);
    const factoryB = screen.getByTestId("factory-card-Factory B");
    expect(
      within(factoryB).queryByRole("button", { name: "Review" })
    ).toBeNull();
    expect(
      within(factoryB).getByRole("button", { name: "Pack" })
    ).toBeInTheDocument();

    // A factory match keeps the whole card.
    fireEvent.change(search, { target: { value: "factory a" } });
    expect(cards()).toEqual(["factory-card-Factory A"]);
    expect(
      within(screen.getByTestId("factory-card-Factory A")).getAllByRole(
        "listitem"
      )
    ).toHaveLength(2);

    fireEvent.change(search, { target: { value: "zzz" } });
    expect(cards()).toEqual([]);
    expect(screen.getByRole("status")).toHaveTextContent(
      "No factories or workflows match zzz"
    );
    // The summary band still describes the whole project.
    expect(document.querySelector(".uv-factories-totals")).toHaveTextContent(
      "4 factories"
    );
  });

  it("selects No Factory as an exact null workflow scope", async () => {
    useFactoryFilterStore.getState().reset();
    mockSummary.mockReturnValue({
      summary: OVERVIEW_FIXTURE,
      isLoading: false,
      error: null,
    });

    render(<WorkflowAtlas />);

    openFactoryCard("No Factory");
    await waitFor(() => expect(stationNames()).toEqual(["Unclassified"]));
    expect(
      screen.getByRole("heading", { level: 1, name: "No Factory" })
    ).toBeInTheDocument();
  });

  it("reveals an outside workflow without losing the filtered canvas", async () => {
    useFactoryFilterStore.getState().reset();
    mockSummary.mockReturnValue({
      summary: OVERVIEW_FIXTURE,
      isLoading: false,
      error: null,
    });

    render(<WorkflowAtlas />);

    openFactoryCard("Factory A");
    await waitFor(() =>
      expect(stationNames().sort()).toEqual(["Build", "Unnamed workflow"])
    );
    const stub = document.querySelector(
      '[data-part-id][aria-label*="Handoff to Review"]'
    )!;
    fireEvent.click(stub);
    // The outside workflow joins the canvas at step level.
    await waitFor(() => expect(regionNames()).toEqual(["Review"]));
    expect(stationNames().sort()).toEqual(["Build", "Unnamed workflow"]);
    expect(useFactoryFilterStore.getState().factoryName).toBe("Factory A");
  });

  it("draws a factory as workflow stations from where its work starts", async () => {
    mockSummary.mockReturnValue({
      summary: ALL_IN_FACTORY_FIXTURE,
      isLoading: false,
      error: null,
    });

    render(<WorkflowAtlas />);

    await findFactoryCanvas();
    // A factory scope replaces the topology crumb with a way back out.
    const breadcrumb = screen.getByRole("navigation", { name: "Breadcrumb" });
    expect(breadcrumb).toHaveTextContent("Factories/Factory A");
    await waitFor(() =>
      expect(stationNames().sort()).toEqual(["Build", "Review"])
    );
    // No steps until a workflow is opened; each station carries its counts.
    expect(regionNames()).toEqual([]);
    expect(screen.queryByTestId("step-node-Plan")).not.toBeInTheDocument();
    expect(partByTestId("workflow-station-Review")).toHaveAttribute(
      "aria-label",
      expect.stringMatching(/2 active/)
    );
    // Neither workflow is fed by the other, so both start work.
    expect(
      document.querySelectorAll('[data-part-id][aria-label^="Starts here"]')
    ).toHaveLength(2);
    expect(
      within(screen.getByTestId("atlas-workflow-row-Build")).getByText(
        "Starts here"
      )
    ).toBeInTheDocument();

    // zoom widget + search
    expect(screen.getByLabelText(/fit to view/i)).toBeInTheDocument();
    expect(
      screen.getByPlaceholderText(/find a step or workflow/i)
    ).toBeInTheDocument();
    // The step-type legend names every real step type once (no synthetic
    // entry/final/done kinds).
    const legend = screen.getByLabelText("Step types");
    const items = Array.from(legend.querySelectorAll(".lg-item")).map(
      (item) => item.textContent
    );
    expect(items).toHaveLength(8);
    expect(new Set(items).size).toBe(8);
    expect(items).not.toContain("entry");
  });

  it("shows and hides a workflow's steps in place", async () => {
    mockSummary.mockReturnValue({
      summary: ALL_IN_FACTORY_FIXTURE,
      isLoading: false,
      error: null,
    });

    render(<WorkflowAtlas />);
    await waitFor(() =>
      expect(stationNames().sort()).toEqual(["Build", "Review"])
    );
    const row = screen.getByTestId("atlas-workflow-row-Build");
    expect(row).toHaveAttribute("aria-expanded", "false");

    toggleSteps("Build");
    await waitFor(() => expect(regionNames()).toEqual(["Build"]));
    expect(stationNames()).toEqual(["Review"]);
    expect(screen.getByTestId("step-node-Plan")).toBeInTheDocument();
    expect(row).toHaveAttribute("aria-expanded", "true");

    toggleSteps("Build");
    await waitFor(() =>
      expect(stationNames().sort()).toEqual(["Build", "Review"])
    );
    expect(regionNames()).toEqual([]);

    // Clicking a station shows its steps and its details; Enter opens it
    // without the inspector; choosing a step from the list opens it too.
    fireEvent.click(partByTestId("workflow-station-Review"));
    await waitFor(() => expect(regionNames()).toEqual(["Review"]));
    expect(useEntityPanelStore.getState().selection).toMatchObject({
      type: "workflow",
    });
    useEntityPanelStore.getState().reset();
    toggleSteps("Review");
    await waitFor(() => expect(regionNames()).toEqual([]));
    const station = partByTestId("workflow-station-Review");
    fireEvent.keyDown(
      station.querySelector<HTMLElement>("[role='button']") ?? station,
      { key: "Enter" }
    );
    await waitFor(() => expect(regionNames()).toEqual(["Review"]));
    expect(useEntityPanelStore.getState().selection).toBeNull();
    fireEvent.click(screen.getByTestId("atlas-step-row-Plan"));
    await waitFor(() =>
      expect(regionNames().sort()).toEqual(["Build", "Review"])
    );
  });

  it("keeps workflow and step inspectors to the left of normal chat", async () => {
    usePanelLayoutStore.getState().setChatLayout({
      isPresent: true,
      renderedWidth: 432,
      isMaximized: false,
    });
    mockSummary.mockReturnValue({
      summary: ALL_IN_FACTORY_FIXTURE,
      isLoading: false,
      error: null,
    });

    renderAtlasWithEntityHost();
    await findFactoryCanvas();
    await waitFor(() => expect(stationNames()).toContain("Build"));
    toggleSteps("Build");
    await waitFor(() => expect(regionNames()).toContain("Build"));
    const build = document.querySelector(
      '[data-region-header][aria-label^="Build"]'
    )!;

    // A click inspects the workflow; a double-click opens its steps.
    fireEvent.click(build);
    expect(await screen.findByText(/Workflow details/)).toBeInTheDocument();
    const inspector = screen.getByTestId("global-entity-panel");
    expect(inspector).toHaveAttribute("data-chat-adjacent", "true");
    expect(inspector.style.getPropertyValue("--detail-panel-chat-offset")).toBe(
      "calc(432px + var(--frame-inset))"
    );

    fireEvent.click(
      (await screen.findByTestId("step-node-Execute")).querySelector(
        "[data-part-id]"
      )!
    );
    expect(await screen.findByText("Step configuration")).toBeInTheDocument();
    expect(inspector).toHaveAttribute("data-chat-adjacent", "true");
    expect(screen.getAllByTestId("global-entity-panel")).toHaveLength(1);
  });

  it("scopes the canvas to the selected exact factory", async () => {
    mockSummary.mockReturnValue({
      summary: FIXTURE,
      isLoading: false,
      error: null,
    });

    useFactoryFilterStore.getState().reset();
    render(<WorkflowAtlas />);
    expect(stationNames()).toHaveLength(0);

    openFactoryCard("Factory A");

    await findFactoryCanvas();
    await waitFor(() => expect(stationNames()).toEqual(["Build"]));
    expect(
      screen.getByRole("navigation", { name: "Workflows" })
    ).not.toHaveTextContent("Review");
  });
});

describe("WorkflowAtlas — BOARD view", () => {
  beforeEach(() => {
    mockSummary.mockReturnValue({
      summary: FIXTURE,
      isLoading: false,
      error: null,
    });
  });

  it("offers Board only while a factory is selected", async () => {
    useFactoryFilterStore.getState().reset();
    render(<WorkflowAtlas />);

    expect(screen.getByLabelText("Starting workflow")).toBeInTheDocument();
    expect(
      screen.queryByRole("radio", { name: "Board" })
    ).not.toBeInTheDocument();

    act(() => useFactoryFilterStore.getState().setFactoryName("Factory A"));

    expect(screen.getByRole("radio", { name: "Board" })).toBeInTheDocument();
  });

  it("renders the selected factory's board in place of the canvas", async () => {
    render(<WorkflowAtlas />);

    fireEvent.click(screen.getByRole("radio", { name: "Board" }));

    expect(screen.getByTestId("kanban-board-stub")).toHaveTextContent(
      "Factory A"
    );
    expect(screen.getByRole("heading", { level: 1 })).toHaveTextContent(
      "Factory A"
    );
    expect(document.querySelector(".uv-scaler")).not.toBeInTheDocument();
    expect(document.querySelector(".uv-legend")).not.toBeInTheDocument();
    expect(
      screen.queryByPlaceholderText(/find a workflow/i)
    ).not.toBeInTheDocument();
  });

  it("follows the Atlas factory filter", async () => {
    render(<WorkflowAtlas />);
    fireEvent.click(screen.getByRole("radio", { name: "Board" }));

    act(() => useFactoryFilterStore.getState().setFactoryName("Factory B"));

    expect(screen.getByTestId("kanban-board-stub")).toHaveTextContent(
      "Factory B"
    );
  });

  it("returns to the factories page when the factory is cleared", async () => {
    render(<WorkflowAtlas />);
    fireEvent.click(screen.getByRole("radio", { name: "Board" }));

    act(() => useFactoryFilterStore.getState().setFactoryName(null));

    expect(await screen.findByTestId("factories-page")).toBeInTheDocument();
    expect(screen.queryByTestId("kanban-board-stub")).not.toBeInTheDocument();
    expect(screen.queryByRole("radio")).not.toBeInTheDocument();
    expect(
      screen.getByPlaceholderText("Find a factory or workflow…")
    ).toBeInTheDocument();
  });

  it("goes back to the factory flow when leaving Board", async () => {
    render(<WorkflowAtlas />);
    fireEvent.click(screen.getByRole("radio", { name: "Board" }));
    fireEvent.click(screen.getByRole("radio", { name: "Flow" }));

    expect(screen.queryByTestId("kanban-board-stub")).not.toBeInTheDocument();
    await waitFor(() =>
      expect(document.querySelector(".uv-scaler")).toBeInTheDocument()
    );
  });
});

it("keeps shared rendering in Flow and returns through Board and the factories page", async () => {
  mockSummary.mockReturnValue({
    summary: FIXTURE,
    isLoading: false,
    error: null,
  });
  render(<WorkflowAtlas />);
  expect(await findFactoryCanvas()).toBeInTheDocument();
  fireEvent.click(screen.getByRole("radio", { name: "Board" }));
  expect(screen.queryByLabelText("Factory flow")).not.toBeInTheDocument();
  expect(screen.getByTestId("kanban-board-stub")).toHaveTextContent(
    "Factory A"
  );
  fireEvent.click(screen.getByRole("radio", { name: "Flow" }));
  expect(await findFactoryCanvas()).toBeInTheDocument();
  fireEvent.click(screen.getByRole("button", { name: "Factories" }));
  expect(screen.getByTestId("factories-page")).toBeInTheDocument();
  expect(screen.getByLabelText("Starting workflow")).toBeInTheDocument();
  expect(regionNames()).toHaveLength(0);
  expect(stationNames()).toHaveLength(0);
});
