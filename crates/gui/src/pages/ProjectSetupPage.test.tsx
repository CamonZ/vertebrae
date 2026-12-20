import { beforeEach, describe, expect, it, vi } from "vitest";
import { queryClient, queryKeys } from "../query";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { act, createMockTask, createMockWorkflow, render, screen, userEvent, waitFor } from "../test/test-utils";

const mocks = vi.hoisted(() => ({
  getProjects: vi.fn(),
  setCurrentProject: vi.fn(),
  initializeProject: vi.fn(),
  removeProject: vi.fn(),
  navigate: vi.fn(),
  open: vi.fn(),
}));

vi.mock("react-router-dom", async (importOriginal) => {
  const actual = await importOriginal<typeof import("react-router-dom")>();
  return { ...actual, useNavigate: () => mocks.navigate };
});
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: (...args: unknown[]): unknown => mocks.open(...args),
}));
vi.mock("../bindings", () => ({
  commands: {
    getProjects: (...a: unknown[]): unknown => mocks.getProjects(...a),
    setCurrentProject: (...a: unknown[]): unknown => mocks.setCurrentProject(...a),
    initializeProject: (...a: unknown[]): unknown => mocks.initializeProject(...a),
    removeProject: (...a: unknown[]): unknown => mocks.removeProject(...a),
  },
}));

import { ProjectSetupPage } from "./ProjectSetupPage";

const initOk = {
  status: "ok" as const,
  data: { slug: "new-project", project_id: "project-new", project_name: "new-project", path: "/tmp/new-project", project_created: true },
};

describe("ProjectSetupPage", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
    mocks.getProjects.mockResolvedValue({
      status: "ok",
      data: [{ slug: "new-project", project_id: "project-new", path: "/tmp/new-project" }],
    });
    mocks.setCurrentProject.mockResolvedValue({ status: "ok", data: { scope: { project_id: "project-b", connection_id: "account" }, same_connection: true } });
    mocks.initializeProject.mockResolvedValue(initOk);
    mocks.removeProject.mockResolvedValue({ status: "ok", data: null });
    mocks.open.mockResolvedValue("/tmp/new-project");
  });

  it("selects saved projects while retaining caches, and supports removing projects", async () => {
    const scope = getSelectedProjectScope();
    queryClient.setQueryData(queryKeys.tasks.list(scope, null), [createMockTask({ id: "t1", title: "Old" })]);
    queryClient.setQueryData(queryKeys.workflows.list(scope), [createMockWorkflow({ id: "w1" })]);
    let retained = false;
    mocks.navigate.mockImplementation(() => {
      retained = queryClient.getQueryData(queryKeys.tasks.list(scope, null)) !== undefined;
    });

    const { unmount } = render(<ProjectSetupPage />);
    await userEvent.click(await screen.findByText("new-project"));
    await waitFor(() => { expect(mocks.setCurrentProject).toHaveBeenCalledWith("new-project"); });
    expect(retained).toBe(true);
    unmount();

    mocks.getProjects
      .mockResolvedValueOnce({ status: "ok", data: [{ slug: "new-project", project_id: "project-new", path: "/tmp/new-project" }] })
      .mockResolvedValueOnce({ status: "ok", data: [] });
    render(<ProjectSetupPage />);
    await userEvent.click(await screen.findByTitle("Remove from list"));
    await waitFor(() => { expect(mocks.removeProject).toHaveBeenCalledWith("new-project"); });
    expect(await screen.findByTestId("project-phase-form")).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Add your first project" })).toBeInTheDocument();
  });

  it("adds the first project from a folder without asking for backend settings", async () => {
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [] });
    let resolveInit: ((value: typeof initOk) => void) | null = null;
    mocks.initializeProject.mockImplementationOnce(() => new Promise((r) => { resolveInit = r; }));

    render(<ProjectSetupPage />);
    expect(await screen.findByTestId("project-phase-form")).toBeInTheDocument();
    expect(screen.queryByLabelText("Backend URL")).not.toBeInTheDocument();

    await userEvent.click(screen.getByTestId("project-phase-continue"));
    expect(await screen.findByTestId("project-phase-error")).toHaveTextContent("Choose a project folder before continuing.");

    await userEvent.click(screen.getByTestId("project-folder-choose"));
    expect(screen.getByLabelText("Project name")).toHaveValue("new-project");
    await userEvent.click(screen.getByTestId("project-phase-continue"));
    expect(screen.getByTestId("project-phase-continue")).toHaveTextContent("Creating...");

    act(() => { resolveInit?.(initOk); });
    expect(await screen.findByTestId("ignition-screen")).toBeInTheDocument();
    expect(mocks.initializeProject).toHaveBeenCalledWith("/tmp/new-project", "new-project");

    await userEvent.click(screen.getByTestId("ignition-enter"));
    expect(mocks.navigate).toHaveBeenCalledWith("/");
  });

  it("sends a rejected API token to the machine settings and keeps the form", async () => {
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [] });
    mocks.initializeProject.mockResolvedValueOnce({ status: "error", error: { message: "Unauthorized" } });

    render(<ProjectSetupPage />);
    await userEvent.click(await screen.findByTestId("project-folder-choose"));
    await userEvent.click(screen.getByTestId("project-phase-continue"));

    expect(await screen.findByTestId("project-phase-error")).toHaveTextContent("Update it in Settings › This machine");
    expect(screen.getByLabelText("Project name")).toHaveValue("new-project");
    expect(mocks.setCurrentProject).not.toHaveBeenCalled();

    await userEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(mocks.navigate).toHaveBeenCalledWith("/");
  });
});
