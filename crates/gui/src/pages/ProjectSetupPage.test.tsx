import { beforeEach, describe, expect, it, vi } from "vitest";
import { queryClient, queryKeys } from "../query";
import { resetProjectScopedStores } from "../stores/projectLifecycle";
import { getSelectedProjectScope } from "../stores/projectSelection";
import { act, createMockTask, createMockWorkflow, render, screen, userEvent, waitFor } from "../test/test-utils";

const mocks = vi.hoisted(() => ({
  getProjects: vi.fn(),
  setCurrentProject: vi.fn(),
  sacrumConfigStatus: vi.fn(),
  saveSacrumSettings: vi.fn(),
  setupLocalBackend: vi.fn(),
  localBackendRuntimes: vi.fn(),
  progressListen: vi.fn(),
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
    sacrumConfigStatus: (...a: unknown[]): unknown => mocks.sacrumConfigStatus(...a),
    saveSacrumSettings: (...a: unknown[]): unknown => mocks.saveSacrumSettings(...a),
    setupLocalBackend: (...a: unknown[]): unknown => mocks.setupLocalBackend(...a),
    localBackendRuntimes: (...a: unknown[]): unknown => mocks.localBackendRuntimes(...a),
    initializeProject: (...a: unknown[]): unknown => mocks.initializeProject(...a),
    removeProject: (...a: unknown[]): unknown => mocks.removeProject(...a),
  },
  events: { localBackendProgressEvent: { listen: (...a: unknown[]): unknown => mocks.progressListen(...a) } },
}));

import { ProjectSetupPage } from "./ProjectSetupPage";

const initOk = {
  status: "ok" as const,
  data: { slug: "new-project", project_id: "project-new", project_name: "new-project", path: "/tmp/new-project", project_created: true },
};

async function openBackend(choice: "remote" | "local") {
  expect(await screen.findByTestId("backend-choice")).toBeInTheDocument();
  await userEvent.click(screen.getByTestId(`backend-choice-${choice}`));
  await userEvent.click(screen.getByTestId("backend-choice-continue"));
  expect(await screen.findByTestId("project-phase-form")).toBeInTheDocument();
}

describe("ProjectSetupPage", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
    mocks.getProjects.mockResolvedValue({
      status: "ok",
      data: [{ slug: "new-project", project_id: "project-new", path: "/tmp/new-project" }],
    });
    mocks.setCurrentProject.mockResolvedValue({ status: "ok", data: { scope: { project_id: "project-b", connection_id: "account" }, same_connection: true } });
    mocks.sacrumConfigStatus.mockResolvedValue({ status: "ok", data: { config_path: "/tmp/config.toml", config_exists: true, url: "http://localhost:4000", has_token: true } });
    mocks.saveSacrumSettings.mockResolvedValue({ status: "ok", data: { config_path: "/tmp/config.toml", config_exists: true, url: "http://localhost:4000", has_token: true } });
    mocks.initializeProject.mockResolvedValue(initOk);
    mocks.removeProject.mockResolvedValue({ status: "ok", data: null });
    mocks.open.mockResolvedValue("/tmp/new-project");
    mocks.localBackendRuntimes.mockResolvedValue({
      status: "ok",
      data: { saved_runtime: null, options: [{ runtime: "docker", installed: true, diagnostic: null }, { runtime: "podman", installed: true, diagnostic: null }] },
    });
    mocks.setupLocalBackend.mockResolvedValue({ status: "ok", data: { status: "ready", backend_url: "http://127.0.0.1:4400", adoption_message: null } });
    mocks.progressListen.mockResolvedValue(() => undefined);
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
    expect(await screen.findByTestId("backend-choice")).toBeInTheDocument();
  });

  it("requires backend choice, preserves fields across back, and saves changed remote URL", async () => {
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [] });
    render(<ProjectSetupPage />);
    expect(await screen.findByTestId("backend-choice-continue")).toBeDisabled();
    await openBackend("local");
    await userEvent.type(screen.getByLabelText("Project name"), "first-project");
    await userEvent.click(screen.getByTestId("project-back-backend"));
    await openBackend("remote");
    expect(screen.getByLabelText("Project name")).toHaveValue("first-project");

    const url = await screen.findByLabelText("Backend URL");
    await userEvent.clear(url);
    await userEvent.type(url, "https://backend.example.test/graphql");
    await userEvent.click(screen.getByTestId("project-folder-choose"));
    await userEvent.click(screen.getByTestId("project-phase-continue"));
    expect(await screen.findByTestId("ignition-screen")).toBeInTheDocument();
    expect(mocks.saveSacrumSettings).toHaveBeenCalledWith("https://backend.example.test/graphql", "");
  });

  it("handles local runtime selection, pinned runtime, optional podman, and discovery errors", async () => {
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [] });
    const { unmount } = render(<ProjectSetupPage />);
    await openBackend("local");
    await userEvent.selectOptions(await screen.findByLabelText("Container runtime"), "podman");
    expect(screen.getByTestId("selected-backend")).toHaveTextContent("Podman-hosted local backend");
    await userEvent.click(screen.getByTestId("project-folder-choose"));
    await userEvent.click(screen.getByTestId("project-phase-continue"));
    expect(await screen.findByTestId("ignition-screen")).toBeInTheDocument();
    expect(mocks.setupLocalBackend).toHaveBeenCalledWith(false, "podman");
    unmount();

    mocks.localBackendRuntimes.mockResolvedValueOnce({
      status: "ok",
      data: { saved_runtime: "podman", options: [{ runtime: "docker", installed: true, diagnostic: null }, { runtime: "podman", installed: false, diagnostic: "Restore saved Podman." }] },
    });
    const view2 = render(<ProjectSetupPage />);
    await openBackend("local");
    expect(await screen.findByText("Restore saved Podman.")).toBeInTheDocument();
    expect(screen.getByLabelText("Container runtime")).toBeDisabled();
    view2.unmount();

    mocks.localBackendRuntimes.mockRejectedValueOnce(new Error("discovery unavailable"));
    render(<ProjectSetupPage />);
    await openBackend("local");
    expect(await screen.findByRole("alert")).toHaveTextContent("discovery unavailable");
    await userEvent.click(screen.getByTestId("project-folder-choose"));
    await userEvent.click(screen.getByTestId("project-phase-continue"));
    expect(mocks.setupLocalBackend).toHaveBeenCalledTimes(1);
  });

  it("provisions local backend with progress, handles failures, and requires adoption confirmation", async () => {
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [] });
    mocks.progressListen.mockImplementation((cb: (e: { payload: { stage: string; message: string } }) => void) => {
      cb({ payload: { stage: "pulling", message: "Pulling images..." } });
      return Promise.resolve(() => undefined);
    });
    mocks.setupLocalBackend
      .mockResolvedValueOnce({ status: "ok", data: { status: "adoption_required", backend_url: null, adoption_message: "Adopt vertebrae-dev stack." } })
      .mockResolvedValueOnce({ status: "ok", data: { status: "ready", backend_url: "http://127.0.0.1:4400", adoption_message: null } });

    render(<ProjectSetupPage />);
    await openBackend("local");
    expect(await screen.findByTestId("local-backend-progress")).toHaveTextContent("Pulling");
    await userEvent.click(screen.getByTestId("project-folder-choose"));
    await userEvent.click(screen.getByTestId("project-phase-continue"));
    expect(await screen.findByTestId("project-phase-error")).toHaveTextContent("Adopt vertebrae-dev stack.");
    expect(mocks.initializeProject).not.toHaveBeenCalled();

    await userEvent.click(screen.getByTestId("project-phase-continue"));
    expect(await screen.findByTestId("ignition-screen")).toBeInTheDocument();
    expect(mocks.setupLocalBackend).toHaveBeenLastCalledWith(true, "docker");
  });

  it("retries remote config, recovers from rejected API token, and reaches ignition", async () => {
    mocks.getProjects.mockResolvedValue({ status: "ok", data: [] });
    mocks.sacrumConfigStatus
      .mockResolvedValueOnce({ status: "error", error: { message: "Backend config unavailable" } })
      .mockResolvedValueOnce({ status: "ok", data: { config_path: null, config_exists: false, url: "http://localhost:4000", has_token: false } });
    let resolveInit: ((value: typeof initOk) => void) | null = null;
    mocks.initializeProject
      .mockResolvedValueOnce({ status: "error", error: { message: "Unauthorized" } })
      .mockImplementationOnce(() => new Promise((r) => { resolveInit = r; }));

    render(<ProjectSetupPage />);
    await openBackend("remote");
    expect(await screen.findByTestId("project-phase-error")).toHaveTextContent("Backend config unavailable");
    await userEvent.click(screen.getByTestId("backend-status-retry"));

    await userEvent.click(screen.getByTestId("project-folder-choose"));
    await userEvent.type(await screen.findByLabelText("Backend API token"), "bad-token");
    await userEvent.click(screen.getByTestId("project-phase-continue"));
    expect(await screen.findByTestId("project-phase-error")).toHaveTextContent("The backend rejected the API token");
    expect(screen.getByLabelText("Backend API token")).toHaveValue("");

    await userEvent.type(screen.getByLabelText("Backend API token"), "sac_valid");
    await userEvent.click(screen.getByTestId("project-phase-continue"));
    expect(screen.getByTestId("project-phase-continue")).toHaveTextContent("Creating...");

    act(() => { resolveInit?.(initOk); });
    expect(await screen.findByTestId("ignition-screen")).toBeInTheDocument();
    await userEvent.click(screen.getByTestId("ignition-enter"));
    expect(mocks.navigate).toHaveBeenCalledWith("/");
  });
});
