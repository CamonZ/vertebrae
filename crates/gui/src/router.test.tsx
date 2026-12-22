import { testProjectScope } from "./test/test-utils";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import { createMemoryRouter, RouterProvider } from "react-router-dom";
import * as React from "react";
import { isValidElement } from "react";
import { queryClient } from "./query/queryClient";

// The Workflow Atlas (the /design page) lays out via async ELK and is covered
// in depth by its own suite; here we only assert route wiring, so stub it.
vi.mock("./components/WorkflowAtlas", () => ({
  WorkflowAtlas: () => <div data-testid="workflow-atlas">Workflow Atlas</div>,
}));

// Mock the bindings module
vi.mock("./bindings", () => ({
  commands: {
    hasProjectSelected: vi.fn(),
    listWorkflows: vi.fn(),
    getWorkflowWithTaskDetails: vi.fn(),
    getPipelineSummary: vi.fn(),
    getWebsocketStatus: vi.fn(() =>
      Promise.resolve({ status: "ok", data: "connected" })
    ),
    getSacrumConnectionIdentity: vi.fn(() =>
      Promise.resolve({ status: "ok", data: "identity-a" })
    ),
    listDaemonFleet: vi.fn(() =>
      Promise.resolve({
        status: "ok",
        data: { connection_id: "identity-a", daemons: [] },
      })
    ),
    getDaemon: vi.fn(),
    listTasks: vi.fn(),
    getTask: vi.fn(),
    listStepsForWorkflow: vi.fn(),
    listWorkflowTransitions: vi.fn(),
    getTaskExecutions: vi.fn(),
  },
  events: {
    workflowChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
    taskChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
    taskRunChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
    taskStepChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
    taskRunStepChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
    stepChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
    stepTransitionChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
    stepExecutionChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
    workflowTransitionChangedEvent: {
      listen: vi.fn(() => Promise.resolve(() => {})),
    },
  },
}));

// Import after mocking
import { commands } from "./bindings";

// Import page components
import { WorkflowAtlas } from "./components/WorkflowAtlas";
import { TasksPage } from "./pages/TasksPage";
import { DaemonsPage } from "./pages/DaemonsPage";
import { appRoutes } from "./router";
import { RAIL_DESTINATIONS } from "./utils/appDestinations";
import { MachineGuard } from "./machineSetup/FirstRun";
import { chooseDropdownValue } from "./test/dropdown";

/**
 * Helper to create a test router with the new route structure
 */
function createTestRouter(initialEntries: string[]) {
  return createMemoryRouter(
    [
      {
        path: "/design",
        element: <WorkflowAtlas />,
      },
      {
        path: "/tasks",
        element: <TasksPage />,
      },
      {
        path: "/daemons",
        element: <DaemonsPage />,
      },
    ],
    { initialEntries }
  );
}

/**
 * Wrapper component for tests
 */
function TestWrapper({ children }: { children: React.ReactNode }) {
  return (
    <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
  );
}

describe("Router Acceptance Tests", () => {
  beforeEach(() => {
    vi.clearAllMocks();

    // Default mock implementations
    (commands.hasProjectSelected as ReturnType<typeof vi.fn>).mockResolvedValue(
      {
        status: "ok",
        data: true,
      }
    );

    (commands.listWorkflows as ReturnType<typeof vi.fn>).mockResolvedValue({
      status: "ok",
      data: [],
    });

    (commands.getPipelineSummary as ReturnType<typeof vi.fn>).mockResolvedValue(
      {
        status: "ok",
        data: { workflows: [] },
      }
    );

    (commands.listTasks as ReturnType<typeof vi.fn>).mockResolvedValue({
      status: "ok",
      data: [],
    });

    (commands.getTaskExecutions as ReturnType<typeof vi.fn>).mockResolvedValue({
      status: "ok",
      data: [],
    });

    (commands.getTask as ReturnType<typeof vi.fn>).mockResolvedValue({
      status: "ok",
      data: {
        id: "task-123",
        title: "Test Task for Detail Panel",
        level: "task",
        description: "A task to test the detail panel",
        tags: [],
        refs: [],
        sections: [],
        priority: null,
        workflow_id: null,
        current_step_id: null,
        workflow_name: null,
        step_name: null,
        rejection_reason: null,
        parent_id: null,
        dependency_ids: [],
        created_at: "2024-01-01T00:00:00Z",
        updated_at: "2024-01-01T00:00:00Z",
        started_at: null,
        completed_at: null,
      },
    });

    (
      commands.listStepsForWorkflow as ReturnType<typeof vi.fn>
    ).mockResolvedValue({
      status: "ok",
      data: [
        {
          id: "step-backlog",
          workflow_id: "workflow-1",
          name: "backlog",
          order: 0,
          agent_config: {
            model: "claude-3-sonnet",
            system_prompt: "",
            append_system_prompt: "",
            tools: [],
            allowed_tools: [],
            permission_mode: null,
          },
          created_at: null,
          updated_at: null,
        },
        {
          id: "step-in_progress",
          workflow_id: "workflow-1",
          name: "in_progress",
          order: 1,
          agent_config: {
            model: "claude-3-sonnet",
            system_prompt: "",
            append_system_prompt: "",
            tools: [],
            allowed_tools: [],
            permission_mode: null,
          },
          created_at: null,
          updated_at: null,
        },
        {
          id: "step-done",
          workflow_id: "workflow-1",
          name: "done",
          order: 2,
          agent_config: {
            model: "claude-3-sonnet",
            system_prompt: "",
            append_system_prompt: "",
            tools: [],
            allowed_tools: [],
            permission_mode: null,
          },
          created_at: null,
          updated_at: null,
        },
      ],
    });
  });

  describe("Design route ('/design')", () => {
    it("renders the Workflow Atlas at /design", async () => {
      const router = createTestRouter(["/design"]);

      render(
        <TestWrapper>
          <RouterProvider router={router} />
        </TestWrapper>
      );

      await waitFor(() => {
        expect(screen.getByTestId("workflow-atlas")).toBeInTheDocument();
      });
    });
  });

  describe("Tasks route ('/tasks')", () => {
    it("renders TasksPage at /tasks path", async () => {
      const router = createTestRouter(["/tasks"]);

      render(
        <TestWrapper>
          <RouterProvider router={router} />
        </TestWrapper>
      );

      await waitFor(() => {
        expect(
          screen.getByRole("heading", { name: "Tasks" })
        ).toBeInTheDocument();
      });
    });

    it("shows supported task filters and scope chips on TasksPage without status controls", async () => {
      const router = createTestRouter(["/tasks"]);

      render(
        <TestWrapper>
          <RouterProvider router={router} />
        </TestWrapper>
      );

      await waitFor(() => {
        expect(screen.getByLabelText("Filter by level")).toBeInTheDocument();
      });
      expect(
        screen.getByRole("button", { name: "Search tasks" })
      ).toBeInTheDocument();
      expect(screen.queryByText("Status")).not.toBeInTheDocument();
      // The "Done" scope chip is a pressable button; disambiguate from the
      // "Hide done" list control (which also matches /done/i) via its class.
      const doneChip = screen
        .getAllByRole("button", { name: /done/i })
        .find((el) => el.classList.contains("scope-chip"));
      expect(doneChip).toBeInTheDocument();
    });

    it("updates the level filter on TasksPage without status or done filter overrides", async () => {
      const router = createTestRouter(["/tasks"]);

      render(
        <TestWrapper>
          <RouterProvider router={router} />
        </TestWrapper>
      );

      await waitFor(() => {
        expect(commands.listTasks).toHaveBeenCalledWith(null, testProjectScope);
      });
      expect(commands.listTasks).toHaveBeenLastCalledWith(
        expect.not.objectContaining({
          include_done: expect.anything(),
        }), testProjectScope
      );

      chooseDropdownValue(screen.getByLabelText("Filter by level"), "ticket");

      await waitFor(() => {
        expect(commands.listTasks).toHaveBeenCalledWith(
          expect.objectContaining({
            levels: ["ticket"],
            step_names: null,
          }), testProjectScope
        );
      });
      expect(commands.listTasks).toHaveBeenLastCalledWith(
        expect.not.objectContaining({
          include_done: expect.anything(),
        }), testProjectScope
      );
    });

    it("renders task IDs as eight-character short IDs in TasksPage", async () => {
      (commands.listTasks as ReturnType<typeof vi.fn>).mockResolvedValue({
        status: "ok",
        data: [
          {
            id: "feedface-3456-7890-abcd-ef1234567890",
            title: "Short ID task",
            level: "task",
            description: null,
            tags: [],
            refs: [],
            sections: [],
            priority: null,
            workflow_id: null,
            current_step_id: null,
            workflow_name: null,
            step_name: null,
            rejection_reason: null,
            parent_id: null,
            dependency_ids: [],
            run_controls: null,
            archived: false,
            worktree: null,
            created_at: "2024-01-01T00:00:00Z",
            updated_at: "2024-01-01T00:00:00Z",
            started_at: null,
            completed_at: null,
          },
        ],
      });
      const router = createTestRouter(["/tasks"]);

      render(
        <TestWrapper>
          <RouterProvider router={router} />
        </TestWrapper>
      );

      await waitFor(() => {
        expect(screen.getByTestId("task-tree-node-id")).toHaveTextContent(
          "feedface"
        );
      });
      expect(
        screen.queryByText("feedface-3456-7890-abcd-ef1234567890")
      ).not.toBeInTheDocument();
    });
  });

  describe("Route independence", () => {
    it("'/design' and '/tasks' render different components", async () => {
      const designRouter = createTestRouter(["/design"]);
      const { unmount: unmountDesign } = render(
        <TestWrapper>
          <RouterProvider router={designRouter} />
        </TestWrapper>
      );

      await waitFor(() => {
        expect(screen.getByTestId("workflow-atlas")).toBeInTheDocument();
      });

      expect(
        screen.queryByRole("heading", { name: "Tasks" })
      ).not.toBeInTheDocument();

      unmountDesign();

      const tasksRouter = createTestRouter(["/tasks"]);
      render(
        <TestWrapper>
          <RouterProvider router={tasksRouter} />
        </TestWrapper>
      );

      await waitFor(() => {
        expect(
          screen.getByRole("heading", { name: "Tasks" })
        ).toBeInTheDocument();
      });

      expect(screen.queryByTestId("workflow-atlas")).not.toBeInTheDocument();
    });

    it("primary routes render distinct pages", async () => {
      const routes = [{ path: "/tasks", heading: "Tasks" }];

      for (const route of routes) {
        const router = createTestRouter([route.path]);
        const { unmount } = render(
          <TestWrapper>
            <RouterProvider router={router} />
          </TestWrapper>
        );

        await waitFor(() => {
          expect(
            screen.getByRole("heading", { name: route.heading })
          ).toBeInTheDocument();
        });

        // Verify other pages are not rendered
        const otherRoutes = routes.filter((r) => r.path !== route.path);
        for (const other of otherRoutes) {
          expect(
            screen.queryByRole("heading", { name: other.heading })
          ).not.toBeInTheDocument();
        }

        unmount();
      }

      // Design route renders the Workflow Atlas (no page heading)
      const designRouter = createTestRouter(["/design"]);
      const { unmount: unmountDesign } = render(
        <TestWrapper>
          <RouterProvider router={designRouter} />
        </TestWrapper>
      );

      await waitFor(() => {
        expect(screen.getByTestId("workflow-atlas")).toBeInTheDocument();
      });

      unmountDesign();
    });
  });

  describe("Daemons route", () => {
    it("renders the account-scoped fleet directly without a selected project", async () => {
      const router = createTestRouter(["/daemons"]);

      render(
        <TestWrapper>
          <RouterProvider router={router} />
        </TestWrapper>
      );

      await waitFor(() => {
        expect(screen.getByTestId("daemon-fleet-empty")).toBeInTheDocument();
      });
      expect(screen.getByTestId("daemons-page")).toBeInTheDocument();
    });
  });

  describe("Landing page", () => {
    it("opens on the first rail destination, Attention", () => {
      const children = appRoutes.flatMap((route) => route.children ?? []);
      const landing = children.find((child) => child.index)?.element;
      const [first] = RAIL_DESTINATIONS;

      expect(first).toMatchObject({ id: "attention", route: "/attention" });
      expect(isValidElement<{ to: string }>(landing) && landing.props.to).toBe("/attention");
    });
  });

  describe("Machine-level routes", () => {
    it("settings and daemons need a ready machine but no project", () => {
      const children = appRoutes.flatMap((route) => route.children ?? []);
      const guardOf = (path: string) => {
        const element = children.find((child) => child.path === path)?.element;
        return isValidElement(element) ? element.type : null;
      };

      expect(guardOf("settings")).toBe(MachineGuard);
      expect(guardOf("daemons")).toBe(MachineGuard);
      expect(guardOf("tasks")).not.toBe(MachineGuard);
    });
  });

  describe("Removed routes", () => {
    it("the app route config has no top-level board route", () => {
      // The Kanban board is a factory-scoped view inside the Workflow Atlas.
      const paths = appRoutes.flatMap((route) =>
        (route.children ?? []).map((child) => child.path)
      );
      expect(paths).toContain("design");
      expect(paths).not.toContain("board");
    });

    it("'/workflows' does not match any route", () => {
      const router = createTestRouter(["/workflows"]);

      // createMemoryRouter will throw or render nothing for unmatched routes
      // The route simply doesn't exist in the router config
      render(
        <TestWrapper>
          <RouterProvider router={router} />
        </TestWrapper>
      );

      // None of the known pages should render
      expect(
        screen.queryByRole("heading", { name: "Board" })
      ).not.toBeInTheDocument();
      expect(screen.queryByTestId("workflow-atlas")).not.toBeInTheDocument();
      expect(
        screen.queryByRole("heading", { name: "Tasks" })
      ).not.toBeInTheDocument();
    });

    it("'/workflow-pipelines' does not match any route", () => {
      const router = createTestRouter(["/workflow-pipelines"]);

      render(
        <TestWrapper>
          <RouterProvider router={router} />
        </TestWrapper>
      );

      expect(
        screen.queryByRole("heading", { name: "Board" })
      ).not.toBeInTheDocument();
      expect(screen.queryByTestId("workflow-atlas")).not.toBeInTheDocument();
      expect(
        screen.queryByRole("heading", { name: "Tasks" })
      ).not.toBeInTheDocument();
    });
  });
});
