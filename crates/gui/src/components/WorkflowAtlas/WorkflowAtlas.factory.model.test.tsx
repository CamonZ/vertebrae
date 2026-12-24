import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { invoke } from "@tauri-apps/api/core";
import { beforeEach, expect, test, vi } from "vitest";
import type { PipelineSummary } from "../../bindings";
import { useUIStore } from "../../stores/uiStore";
import { act, cleanup, fireEvent, render, screen, within } from "../../test/test-utils";
import { step, workflow } from "./adapter/machineFlow.fixture";
import { WorkflowAtlas } from "./WorkflowAtlas";

vi.mock("./RunConsole", () => ({ RunConsole: () => null }));
vi.mock("../KanbanBoard", () => ({ KanbanBoard: () => null }));

const mockSummary = vi.fn<() => { summary: PipelineSummary; isLoading: boolean; error: null }>();
vi.mock("../../hooks/usePipelineSummary", () => ({ usePipelineSummary: () => mockSummary() }));

vi.stubGlobal("Worker", class {
  postMessage() { /* noop */ }
  terminate() { /* noop */ }
});

const WORKFLOW_IDS = ["a", "b", "c"] as const;
const FACTORIES = ["Delivery", "Review", "No Factory"] as const;
const ALL_FACTORIES = "All factories";

type WorkflowId = (typeof WORKFLOW_IDS)[number];
type Factory = (typeof FACTORIES)[number];
type Panel = { type: "workflow" | "step"; workflowId: WorkflowId };

interface Model {
  factoryOf: Record<WorkflowId, Factory>;
  shown: Factory | typeof ALL_FACTORIES;
  panel: Panel | null;
  rerender: () => void;
}

const store = () => useUIStore.getState();

function publishSummary(factoryOf: Model["factoryOf"]) {
  const workflows = WORKFLOW_IDS.map((id) => ({
    ...workflow(id, [step(`${id}-step`, "finish", 0)]),
    factory_name: factoryOf[id] === "No Factory" ? null : factoryOf[id],
  }));

  mockSummary.mockReturnValue({ summary: { workflows }, isLoading: false, error: null });
}

function chooseFactory(label: string) {
  fireEvent.click(screen.getByTestId("atlas-factory-filter-select"));
  fireEvent.click(within(screen.getByRole("listbox")).getByText(label));
}

function openFactoryCard(factory: Factory) {
  fireEvent.click(within(screen.getByTestId(`factory-card-${factory}`)).getByText(factory));
}

function openPanel({ type, workflowId }: Panel) {
  act(() => {
    if (type === "workflow") store().openWorkflow(workflowId);
    else store().openStep(`${workflowId}-step`, workflowId);
  });
}

function followPanel(model: Model) {
  if (model.panel && model.shown !== ALL_FACTORIES) model.shown = model.factoryOf[model.panel.workflowId];
}

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    chooseFactory: (tc, model) => {
      const populated = FACTORIES.filter((factory) => Object.values(model.factoryOf).includes(factory));
      const atRoot = model.shown === ALL_FACTORIES;
      const next = tc.draw(gs.sampledFrom<Model["shown"]>(atRoot ? populated : [ALL_FACTORIES, ...populated]));

      if (atRoot && next !== ALL_FACTORIES) openFactoryCard(next);
      else chooseFactory(next);

      model.shown = next;
      if (model.panel && next !== ALL_FACTORIES && model.factoryOf[model.panel.workflowId] !== next) model.panel = null;
    },
    openPanel: (tc, model) => {
      const panel: Panel = {
        type: tc.draw(gs.sampledFrom<Panel["type"]>(["workflow", "step"])),
        workflowId: tc.draw(gs.sampledFrom(WORKFLOW_IDS)),
      };
      openPanel(panel);

      model.panel = panel;
      followPanel(model);
    },
    moveWorkflow: (tc, model) => {
      const id = tc.draw(gs.sampledFrom(WORKFLOW_IDS));
      model.factoryOf = { ...model.factoryOf, [id]: tc.draw(gs.sampledFrom(FACTORIES)) };

      publishSummary(model.factoryOf);
      model.rerender();

      followPanel(model);
      if (!Object.values(model.factoryOf).some((factory) => factory === model.shown)) model.shown = ALL_FACTORIES;
    },
    switchView: (tc, model) => {
      if (model.shown === ALL_FACTORIES) return;

      fireEvent.click(screen.getByText(tc.draw(gs.sampledFrom(["Flow", "Board"]))));
    },
  },
  invariants: {
    matchesModel: {
      alwaysCheck: true,
      check: (_tc, { shown, panel }) => {
        const heading = shown === ALL_FACTORIES ? "Workflow factories" : shown;
        const { selection } = store().project;

        expect(screen.getByText(heading, { selector: "h1" })).toBeInTheDocument();
        if (panel) expect(selection).toMatchObject(panel);
        else expect(selection).toBeNull();
      },
    },
  },
};

beforeEach(() => {
  vi.mocked(invoke).mockResolvedValue(null);
});

test("the chosen factory wins over the open panel, and the page follows a panel that moves", () => {
  hegel.test(
    (tc) => {
      cleanup();
      store().resetEntityPanel();
      store().setFactoryName(null);

      const factoryOf: Model["factoryOf"] = { a: "Delivery", b: "Review", c: "No Factory" };
      publishSummary(factoryOf);
      const { rerender } = render(<WorkflowAtlas />);

      hegel.stateful.run(tc, machine, {
        factoryOf,
        shown: ALL_FACTORIES,
        panel: null,
        rerender: () => { rerender(<WorkflowAtlas />); },
      });
    },
    { testCases: 30 },
  );
}, 30_000);
