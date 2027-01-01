/**
 * Walks generated histories through the real routes, rail, panel host and
 * stores, and compares what is open with a model of a browser history whose
 * entries remember what View work was chosen over.
 */
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { EMPTY_WORKSPACE, isRunPane, shownEntry } from "../chat/chatWorkspace";
import { runNavigation } from "../chat/runNavigation";
import { GlobalEntityPanelHost } from "../components/GlobalEntityPanelHost";
import { Sidebar } from "../components/Sidebar";
import { TaskWorkLink } from "../components/Daemons/TaskWorkLink";
import { queryClient } from "../query";
import { appRoutes } from "../router";
import { useChatStore } from "../stores/chatStore";
import { initializeProjectScope } from "../stores/projectSelection";
import { useUIStore } from "../stores/uiStore";
import { required } from "../test/required";
import { testProjectScope } from "../test/test-utils";
import { Desk, taskOf, type Place } from "../test/workHistoryModel";

const reader = vi.hoisted(() => ({ offset: 0 }));

vi.mock("../machineSetup/useMachineSetup", () => ({ useMachineReadiness: () => "ready" }));
vi.mock("./useLocalChat", () => ({ useOpenChat: () => vi.fn() }));
vi.mock("./useRemoteWorkspace", () => ({
  useRemoteWorkspace: () => ({ data: null, error: null, errorKind: null, isRefreshing: true, refetch: vi.fn() }),
}));
vi.mock("./useTaskPlacements", () => ({ useTaskPlacements: () => ({ data: [] }) }));
vi.mock("../components/Artifacts/ArtifactPanelHost", () => ({ ArtifactPanelHost: () => null }));
vi.mock("../components/WorkflowAtlas", () => ({ WorkflowAtlas: () => null }));
vi.mock("../components/TaskDetail", () => ({
  TaskDetailPanel: ({ taskId, closing }: { taskId: string; closing: boolean }) =>
    closing ? null : (
      <section data-testid="task">
        <TaskWorkLink locationId="studio" projectId="project-1" taskId={taskId} />
      </section>
    ),
}));
vi.mock("../pages", async () => {
  const { TaskWorkPage } = await import("../pages/daemons/TaskWorkPage");
  const Page = () => null;
  return {
    TaskWorkPage, AttentionPage: Page, TasksPage: Page, ArtifactsPage: Page, SettingsPage: Page, DaemonsPage: Page,
    DictationPreviewPage: Page, FlowPlayerDevPage: Page, NewReviewPage: Page, ReviewsPage: Page,
    ThinkingLinesGalleryPage: Page, ReviewPage: Page, ParakeetPage: Page,
  };
});
/** The shell's parts that act on a page change, in their order, and the shown run. */
vi.mock("../components", () => ({
  AppShell: ({ children }: { children: ReactNode }) => (
    <>
      <Sidebar />
      {children}
      <Run />
      <GlobalEntityPanelHost />
    </>
  ),
}));

const shownRun = () => {
  const { panelOpen, paneLayout } = useChatStore.getState();
  const pane = panelOpen ? shownEntry(paneLayout) : null;
  return isRunPane(pane) ? pane : null;
};

function Run() {
  useChatStore((state) => state.paneLayout);
  useChatStore((state) => state.panelOpen);
  const pane = shownRun();

  return pane && (
    <section data-testid="run">
      <TaskWorkLink
        locationId="attic"
        projectId="project-1"
        taskId={pane.taskId}
        reading={() => ({ kind: "row", visitId: "visit", rowKey: null, offset: reader.offset })}
      />
    </section>
  );
}

function observed(): Place {
  const pane = shownRun();
  const { project, chrome } = useUIStore.getState();
  const { visitId, trail } = pane ? runNavigation(pane) : { visitId: null, trail: [] };

  return {
    task: project.selection?.type === "task" ? project.selection.taskId : null,
    chat: pane && {
      tab: {
        run: pane.runId,
        step: visitId,
        trail: trail.map(({ place }) => place.visitId),
        offset: pane.scrollRequest?.reading?.kind === "row" ? pane.scrollRequest.reading.offset : null,
      },
      isExpanded: chrome.chatPanelPresentation === "expanded",
    },
  };
}

function openApp() {
  const router = createMemoryRouter(appRoutes, { initialEntries: ["/tasks"] });
  render(
    <QueryClientProvider client={queryClient}>
      <RouterProvider router={router} />
    </QueryClientProvider>
  );
  return router;
}

const viewWorkFrom = (surface: "task" | "run") => within(screen.getByTestId(surface)).getByText("View work");

const RAIL = { tasks: "/tasks", artifacts: "/artifacts", daemons: "/daemons" } as const;
const PAGES = Object.keys(RAIL) as (keyof typeof RAIL)[];

describe("returning from a task's work", () => {
  beforeEach(() => {
    initializeProjectScope(testProjectScope);
  });
  afterEach(cleanup);

  const reset = () => {
    useUIStore.getState().resetEntityPanel();
    useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: EMPTY_WORKSPACE, panelOpen: false });
  };

  it("reopens the task, run and step that View work was chosen over, in any history", async () => {
    await hegel.testAsync(async (tc) => {
      reset();
      const router = openApp();
      const desk = new Desk();

      const steps = {
        openTask: () => {
          const task = tc.draw(gs.sampledFrom(["a", "b"]));
          act(() => { useUIStore.getState().openTask(task); });
          desk.open = { ...desk.open, task };
        },
        closeTask: () => {
          act(() => { useUIStore.getState().close(); });
          desk.open = { ...desk.open, task: null };
        },
        openRun: () => {
          const run = tc.draw(gs.sampledFrom(["r1", "r2"]));
          const isExpanded = tc.draw(gs.booleans());
          act(() => {
            useUIStore.getState().setChatPanelPresentation(isExpanded ? "expanded" : "compact");
            useChatStore.getState().openRunPane({ taskId: taskOf(run), runId: run });
          });
          desk.showRun(run, isExpanded);
        },
        chooseStep: () => {
          const { tab } = required(desk.open.chat);
          const step = tc.draw(gs.sampledFrom(["s1", "s2"]));
          act(() => {
            useChatStore.getState().goToRunPlace(
              required(shownRun()).id, { taskId: taskOf(tab.run), runId: tab.run, visitId: step }, { kind: "tail" }
            );
          });
          desk.showStep(step);
        },
        closeRuns: () => {
          act(() => { useChatStore.setState({ paneLayout: EMPTY_WORKSPACE, panelOpen: false }); });
          desk.closeRuns();
        },
        viewWorkOfTask: () => {
          const task = required(desk.open.task);
          fireEvent.click(viewWorkFrom("task"));
          desk.viewWork("studio", task, null);
        },
        viewWorkOfRun: () => {
          const { run } = required(desk.open.chat).tab;
          reader.offset = tc.draw(gs.integers({ minValue: 1, maxValue: 99 }));
          fireEvent.click(viewWorkFrom("run"));
          desk.viewWork("attic", taskOf(run), reader.offset);
        },
        useRail: () => {
          const page = tc.draw(gs.sampledFrom(PAGES.filter((name) => RAIL[name] !== desk.entry.path)));
          fireEvent.click(screen.getByTestId(`sidebar-nav-${page}`));
          desk.visit(RAIL[page]);
        },
        pressBack: () => {
          fireEvent.click(screen.getByText("← Back"));
          desk.move(-1);
        },
        nativeBack: async () => {
          await act(() => router.navigate(-1));
          desk.move(-1);
        },
        nativeForward: async () => {
          await act(() => router.navigate(1));
          desk.move(1);
        },
        switchView: () => {
          const other = screen.getAllByRole("radio").find((radio) => radio.getAttribute("aria-checked") !== "true");
          fireEvent.click(required(other));
          desk.replace();
        },
      };

      const possible = (): (keyof typeof steps)[] => [
        "openTask", "openRun", "useRail",
        ...(desk.open.task ? (["closeTask", "viewWorkOfTask", "viewWorkOfTask"] as const) : []),
        ...(desk.open.chat ? (["chooseStep", "closeRuns", "viewWorkOfRun", "viewWorkOfRun"] as const) : []),
        ...(desk.canGoBack ? (["nativeBack", "nativeBack"] as const) : []),
        ...(desk.canGoForward ? (["nativeForward"] as const) : []),
        ...(desk.isWorkPage ? (["pressBack", "pressBack", "switchView"] as const) : []),
      ];

      try {
        for (let step = 0; step < 14; step += 1) {
          await steps[tc.draw(gs.sampledFrom(possible()))]();
          await act(() => Promise.resolve());

          expect(router.state.location.pathname).toBe(desk.entry.path);
          expect(observed()).toEqual(desk.open);
        }
      } finally {
        cleanup();
      }
    }, { testCases: 300 });
  }, 60_000);

  it("keeps the first way back when View work is chosen again on the page it leads to", async () => {
    reset();
    const router = openApp();
    for (let visit = 0; visit < 2; visit += 1) {
      act(() => { useUIStore.getState().openTask("a"); });
      fireEvent.click(viewWorkFrom("task"));
    }

    await act(() => router.navigate(-1));
    act(() => { useUIStore.getState().close(); });
    await act(() => router.navigate(-1));

    expect(router.state.location.pathname).toBe("/tasks");
    expect(observed().task).toBe("a");
  });

  it("reopens a task in its own project after the selected project changed", async () => {
    reset();
    const router = openApp();
    act(() => { useUIStore.getState().openTask("a"); });
    fireEvent.click(viewWorkFrom("task"));

    act(() => { initializeProjectScope({ ...testProjectScope, project_id: "other" }); });
    await act(() => router.navigate(-1));

    expect(useUIStore.getState().project.selection).toEqual({
      type: "task", taskId: "a", target: { kind: "project", scope: testProjectScope },
    });
  });
});
