import { QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProjectScope } from "../../bindings";
import { queryClient } from "../../query/queryClient";
import { useEntityPanelStore } from "../../stores/entityPanelStore";
import { usePanelFocusStore } from "../../stores/panelFocusStore";
import { resetProjectScopedStores } from "../../stores/projectScopedStores";
import {
  getSelectedProjectScope,
  initializeProjectScope,
} from "../../stores/projectSelection";
import { ChatMessages } from "../ChatWindow/ChatMessages";
import { GlobalEntityPanelHost } from "../GlobalEntityPanelHost";
import { MarkdownContent } from "./MarkdownContent";
import type { Statechart } from "../Artifacts/statechart";
import type { StatechartLayout } from "../Artifacts/statechartLayout";
import {
  buildDataset,
  datasetFor,
  IDS,
  makeStep,
  SAVED_PROJECTS,
  SCOPE_A,
  SCOPE_B,
  stubLayoutFor,
  type ProjectDataset,
} from "./chatEntityScopeFixtures";

const mockedCommands = vi.hoisted(() => ({
  getProjects: vi.fn(),
  getLocalFileRoots: vi.fn(),
  listArtifactPresentations: vi.fn(),
  findArtifactPresentation: vi.fn(),
  listTaskArtifacts: vi.fn(),
  getTask: vi.fn(),
  listTasks: vi.fn(),
  listWorkflows: vi.fn(),
  getStep: vi.fn(),
  getPipelineSummary: vi.fn(),
}));

vi.mock("../../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../bindings")>();
  return {
    ...actual,
    commands: { ...actual.commands, ...mockedCommands },
    events: {
      ...actual.events,
      taskChangedEvent: { listen: vi.fn(() => Promise.resolve(() => {})) },
    },
  };
});

vi.mock("../Artifacts/statechartLayout", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("../Artifacts/statechartLayout")>();
  return {
    ...actual,
    layoutStatechart: vi.fn((machine: Statechart): Promise<StatechartLayout> =>
      stubLayoutFor(machine)
    ),
  };
});

vi.mock("./FlowSpecView", () => ({
  FlowSpecView: ({ source }: { source: string }) => (
    <span data-testid="flow-spec-stub">{source}</span>
  ),
}));

function installDatasetCommands(
  datasets: Partial<Record<string, ProjectDataset>>
) {
  mockedCommands.getProjects.mockResolvedValue({ status: "ok", data: SAVED_PROJECTS });
  mockedCommands.getLocalFileRoots.mockResolvedValue({ status: "ok", data: [] });
  mockedCommands.listWorkflows.mockResolvedValue({ status: "ok", data: [] });
  mockedCommands.listTaskArtifacts.mockResolvedValue({ status: "ok", data: [] });
  mockedCommands.listTasks.mockImplementation((_f: unknown, scope: ProjectScope | null) =>
    Promise.resolve({
      status: "ok",
      data: Object.values(datasetFor(datasets, scope)?.tasks ?? {}),
    })
  );
  mockedCommands.listArtifactPresentations.mockImplementation((scope: ProjectScope | null) =>
    Promise.resolve({ status: "ok", data: datasetFor(datasets, scope)?.artifacts ?? [] })
  );
  mockedCommands.findArtifactPresentation.mockImplementation(
    (artifactId: string, scope: ProjectScope | null) =>
      Promise.resolve({
        status: "ok",
        data:
          datasetFor(datasets, scope)?.artifacts.find((item) => item.id === artifactId) ??
          null,
      })
  );
  mockedCommands.getTask.mockImplementation((taskId: string, scope: ProjectScope | null) => {
    const found = datasetFor(datasets, scope)?.tasks[taskId];
    return Promise.resolve(
      found
        ? { status: "ok", data: found }
        : { status: "error", error: { code: "NOT_FOUND", message: `Task ${taskId} not found` } }
    );
  });
  mockedCommands.getPipelineSummary.mockImplementation((scope: ProjectScope | null) =>
    Promise.resolve({
      status: "ok",
      data: datasetFor(datasets, scope)?.summary ?? { workflows: [] },
    })
  );
  mockedCommands.getStep.mockImplementation((_stepId: string, scope: ProjectScope | null) => {
    const found = datasetFor(datasets, scope)?.step;
    return Promise.resolve(
      found
        ? { status: "ok", data: found }
        : { status: "error", error: { code: "NOT_FOUND", message: "Step not found" } }
    );
  });
}

function renderConversation(text: string, projectPath: string | null) {
  return render(
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={["/chat"]}>
        <ChatMessages
          sessionId={`session-${projectPath ?? "none"}`}
          projectPath={projectPath}
          messages={[
            {
              kind: "assistant",
              text,
              timestamp: "2026-12-13T18:00:00Z",
            },
          ]}
          assistantLabel="Assistant"
          isEmpty={false}
          isActive={false}
          isWaiting={false}
          activityLabel={null}
          compactionSummary={null}
          streamingAssistant={null}
        />
        <GlobalEntityPanelHost />
      </MemoryRouter>
    </QueryClientProvider>
  );
}

const UNAVAILABLE_MSG =
  "This conversation is not associated with an available project.";

describe("chat Vertebrae entity link project scoping", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    queryClient.clear();
    resetProjectScopedStores();
    useEntityPanelStore.getState().reset();
    usePanelFocusStore.getState().reset();
    initializeProjectScope(SCOPE_B);
  });

  afterEach(() => {
    cleanup();
    queryClient.clear();
    useEntityPanelStore.getState().reset();
    usePanelFocusStore.getState().reset();
  });

  it("renders inline statechart/flow and opens all entity types from conversation project A while project B stays selected", async () => {
    installDatasetCommands({
      [SCOPE_A.project_id]: buildDataset(SCOPE_A.project_id, "Alpha"),
      [SCOPE_B.project_id]: buildDataset(SCOPE_B.project_id, "Beta"),
    });

    const text = [
      `[Chart Link](vtb://artifact/${IDS.statechart})`,
      `[Flow Link](vtb://artifact/${IDS.flow})`,
      `[Doc Link](vtb://artifact/${IDS.document})`,
      `[Epic Link](vtb://epic/${IDS.epic})`,
      `[Ticket Link](vtb://ticket/${IDS.ticket})`,
      `[Task Link](vtb://task/${IDS.task})`,
      `[Workflow Link](vtb://workflow/${IDS.workflow})`,
      `[Step Link](vtb://step/${IDS.step})`,
    ].join("\n\n");

    const user = userEvent.setup();
    renderConversation(text, "/repo/alpha");

    expect(await screen.findByText("Alpha Statechart")).toBeInTheDocument();
    expect(screen.queryByText("Beta Statechart")).toBeNull();
    expect(await screen.findByTestId("flow-spec-stub")).toHaveTextContent(
      "flow Alpha Flow"
    );

    await user.click(screen.getByRole("link", { name: `Open artifact ${IDS.document}` }));
    expect(await screen.findByRole("heading", { name: "Alpha Doc" })).toBeInTheDocument();
    expect(screen.queryByRole("heading", { name: "Beta Doc" })).toBeNull();
    expect(screen.getByTestId("cross-project-indicator")).toHaveTextContent("alpha");

    await user.click(screen.getByRole("link", { name: `Open epic ${IDS.epic}` }));
    expect(await screen.findByText("Alpha Epic")).toBeInTheDocument();
    expect(
      within(screen.getByTestId("task-detail-panel")).getByTestId(
        "cross-project-indicator"
      )
    ).toHaveTextContent("alpha");

    await user.click(screen.getByRole("link", { name: `Open ticket ${IDS.ticket}` }));
    expect(await screen.findByText("Alpha Ticket")).toBeInTheDocument();

    await user.click(screen.getByRole("link", { name: `Open task ${IDS.task}` }));
    expect(await screen.findByText("Alpha Task")).toBeInTheDocument();

    await user.click(screen.getByRole("link", { name: `Open workflow ${IDS.workflow}` }));
    expect(await screen.findByText("Alpha Workflow")).toBeInTheDocument();

    await user.click(screen.getByRole("link", { name: `Open step ${IDS.step}` }));
    expect(await screen.findByText("Alpha Step")).toBeInTheDocument();

    expect(getSelectedProjectScope()).toEqual(SCOPE_B);
  });

  it("handles missing/unavailable associations, absent entities, and keeps outside-chat links on the selected project", async () => {
    const datasets: Partial<Record<string, ProjectDataset>> = {
      [SCOPE_A.project_id]: {
        artifacts: [],
        tasks: {},
        summary: { workflows: [] },
        step: makeStep("Unused"),
      },
      [SCOPE_B.project_id]: buildDataset(SCOPE_B.project_id, "Beta"),
    };
    installDatasetCommands(datasets);

    const text = [
      `[My Chart](vtb://artifact/${IDS.statechart})`,
      `[My Ticket](vtb://ticket/${IDS.ticket})`,
      `[My Workflow](vtb://workflow/${IDS.workflow})`,
      `[My Step](vtb://step/${IDS.step})`,
    ].join(" ");

    const user = userEvent.setup();
    const unassociated = renderConversation(text, null);

    expect(screen.getByText("My Chart")).toBeInTheDocument();
    expect(screen.getByText("My Ticket")).toBeInTheDocument();
    expect(screen.queryByText("Beta Statechart")).toBeNull();
    expect(mockedCommands.listArtifactPresentations).not.toHaveBeenCalled();

    await user.click(screen.getByRole("link", { name: `Open artifact ${IDS.statechart}` }));
    expect(await screen.findByText(UNAVAILABLE_MSG)).toBeInTheDocument();
    expect(mockedCommands.findArtifactPresentation).not.toHaveBeenCalled();

    await user.click(screen.getByRole("link", { name: `Open ticket ${IDS.ticket}` }));
    expect(await screen.findByTestId("global-entity-panel-status")).toHaveTextContent(
      UNAVAILABLE_MSG
    );
    expect(mockedCommands.getTask).not.toHaveBeenCalled();

    await user.click(screen.getByRole("link", { name: `Open workflow ${IDS.workflow}` }));
    expect(await screen.findByTestId("global-entity-panel-status")).toHaveTextContent(
      UNAVAILABLE_MSG
    );
    expect(mockedCommands.getPipelineSummary).not.toHaveBeenCalled();

    unassociated.unmount();
    useEntityPanelStore.getState().reset();
    vi.clearAllMocks();
    installDatasetCommands(datasets);

    const absentInAlpha = renderConversation(text, "/repo/alpha");
    await waitFor(() => {
      expect(mockedCommands.listArtifactPresentations).toHaveBeenCalledWith(SCOPE_A);
    });
    expect(screen.getByText("My Chart")).toBeInTheDocument();
    expect(screen.queryByText("Beta Statechart")).toBeNull();

    await user.click(screen.getByRole("link", { name: `Open artifact ${IDS.statechart}` }));
    expect(
      await screen.findByText(
        "This artifact is missing or unavailable in this project."
      )
    ).toBeInTheDocument();
    expect(mockedCommands.findArtifactPresentation).toHaveBeenCalledWith(
      IDS.statechart,
      SCOPE_A
    );

    await user.click(screen.getByRole("link", { name: `Open workflow ${IDS.workflow}` }));
    expect(await screen.findByTestId("global-entity-panel-status")).toHaveTextContent(
      "The linked workflow or step is not available in this project."
    );
    expect(mockedCommands.getPipelineSummary).toHaveBeenCalledWith(SCOPE_A);

    absentInAlpha.unmount();
    useEntityPanelStore.getState().reset();
    vi.clearAllMocks();
    installDatasetCommands(datasets);

    render(
      <QueryClientProvider client={queryClient}>
        <MemoryRouter initialEntries={["/tasks"]}>
          <MarkdownContent text={text} />
          <GlobalEntityPanelHost />
        </MemoryRouter>
      </QueryClientProvider>
    );

    expect(await screen.findByText("Beta Statechart")).toBeInTheDocument();
    await user.click(screen.getByRole("link", { name: `Open ticket ${IDS.ticket}` }));
    expect(await screen.findByText("Beta Ticket")).toBeInTheDocument();
  });
});
