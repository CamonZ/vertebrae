import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ProjectScope, SavedProject } from "../../bindings";
import {
  useEntityPanelStore,
  useSelectedProjectArtifactId,
  useSelectedProjectEntitySelection,
  useSelectedProjectTaskId,
} from "../../stores/entityPanelStore";
import { usePanelFocusStore } from "../../stores/panelFocusStore";
import { resetProjectScopedStores } from "../../stores/projectScopedStores";
import { initializeProjectScope } from "../../stores/projectSelection";
import { ChatMessages } from "../ChatWindow/ChatMessages";
import { GlobalEntityPanelHost } from "../GlobalEntityPanelHost";
import {
  buildDataset,
  datasetFor,
  IDS,
  SAVED_PROJECTS,
  SCOPE_A,
  SCOPE_B,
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

function SelectedProjectSelectionProbe() {
  const taskId = useSelectedProjectTaskId();
  const artifactId = useSelectedProjectArtifactId();
  const selection = useSelectedProjectEntitySelection();

  return (
    <output data-testid="selected-project-probe">
      {JSON.stringify({
        taskId,
        artifactId,
        selectionType: selection?.type ?? null,
      })}
    </output>
  );
}

describe("chat Vertebrae entity link edge cases", () => {
  let client: QueryClient;

  beforeEach(() => {
    client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    vi.clearAllMocks();
    resetProjectScopedStores();
    useEntityPanelStore.getState().reset();
    usePanelFocusStore.getState().reset();
    initializeProjectScope(SCOPE_B);
  });

  afterEach(() => {
    cleanup();
    client.clear();
    useEntityPanelStore.getState().reset();
    usePanelFocusStore.getState().reset();
  });

  it("shows loading and recovers automatically when a chat link is clicked while savedProjects is pending", async () => {
    let resolveProjects!: (value: { status: "ok"; data: SavedProject[] }) => void;
    const pendingProjects = new Promise<{ status: "ok"; data: SavedProject[] }>(
      (resolve) => {
        resolveProjects = resolve;
      }
    );

    const datasets = {
      [SCOPE_A.project_id]: buildDataset(SCOPE_A.project_id, "Alpha"),
      [SCOPE_B.project_id]: buildDataset(SCOPE_B.project_id, "Beta"),
    };

    mockedCommands.getProjects.mockReturnValue(pendingProjects);
    mockedCommands.getLocalFileRoots.mockResolvedValue({ status: "ok", data: [] });
    mockedCommands.listWorkflows.mockResolvedValue({ status: "ok", data: [] });
    mockedCommands.listTaskArtifacts.mockResolvedValue({ status: "ok", data: [] });
    mockedCommands.listTasks.mockImplementation((_f: unknown, scope: ProjectScope | null) =>
      Promise.resolve({
        status: "ok",
        data: Object.values(datasetFor(datasets, scope)?.tasks ?? {}),
      })
    );
    mockedCommands.listArtifactPresentations.mockImplementation(
      (scope: ProjectScope | null) =>
        Promise.resolve({
          status: "ok",
          data: datasetFor(datasets, scope)?.artifacts ?? [],
        })
    );
    mockedCommands.getTask.mockImplementation(
      (taskId: string, scope: ProjectScope | null) => {
        const found = datasetFor(datasets, scope)?.tasks[taskId];
        return Promise.resolve(
          found
            ? { status: "ok", data: found }
            : { status: "error", error: { code: "NOT_FOUND", message: "Not found" } }
        );
      }
    );

    const user = userEvent.setup();
    render(
      <QueryClientProvider client={client}>
        <MemoryRouter initialEntries={["/chat"]}>
          <ChatMessages
            sessionId="session-pending"
            projectPath="/repo/alpha"
            messages={[
              {
                kind: "assistant",
                text: `[Pending Ticket](vtb://ticket/${IDS.ticket})`,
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
          <SelectedProjectSelectionProbe />
        </MemoryRouter>
      </QueryClientProvider>
    );

    await user.click(
      screen.getByRole("link", { name: `Open ticket ${IDS.ticket}` })
    );

    expect(
      await screen.findByTestId("global-entity-panel-status")
    ).toHaveTextContent("Resolving conversation project...");
    expect(mockedCommands.getTask).not.toHaveBeenCalled();

    act(() => {
      resolveProjects({ status: "ok", data: SAVED_PROJECTS });
    });

    expect(await screen.findByText("Alpha Ticket")).toBeInTheDocument();
    expect(mockedCommands.getTask).toHaveBeenCalledWith(IDS.ticket, SCOPE_A);
    expect(screen.getByTestId("selected-project-probe")).toHaveTextContent(
      JSON.stringify({ taskId: null, artifactId: null, selectionType: null })
    );
  });

  it("does not highlight selected project B selectors when same-ID Project A entities are opened", () => {
    render(
      <QueryClientProvider client={client}>
        <SelectedProjectSelectionProbe />
      </QueryClientProvider>
    );

    act(() => {
      useEntityPanelStore.getState().openTask(IDS.ticket, {
        kind: "project",
        scope: SCOPE_A,
      });
    });
    expect(screen.getByTestId("selected-project-probe")).toHaveTextContent(
      JSON.stringify({ taskId: null, artifactId: null, selectionType: null })
    );

    act(() => {
      useEntityPanelStore.getState().openArtifact(IDS.document, {
        kind: "project",
        scope: SCOPE_A,
      });
    });
    expect(screen.getByTestId("selected-project-probe")).toHaveTextContent(
      JSON.stringify({ taskId: null, artifactId: null, selectionType: null })
    );

    act(() => {
      useEntityPanelStore.getState().openTask(IDS.ticket, {
        kind: "project",
        scope: SCOPE_B,
      });
    });
    expect(screen.getByTestId("selected-project-probe")).toHaveTextContent(
      JSON.stringify({
        taskId: IDS.ticket,
        artifactId: null,
        selectionType: "task",
      })
    );
  });
});
