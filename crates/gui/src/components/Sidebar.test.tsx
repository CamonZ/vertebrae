import { describe, expect, it, vi, beforeEach } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter, Routes, Route, useLocation } from "react-router-dom";
import userEvent from "@testing-library/user-event";
import { Sidebar } from "./Sidebar";
import { useChatStore } from "../stores/chatStore";
import { useShellStore } from "../stores/shellStore";
import {
  resetGuiUpdateState,
  useGuiUpdateStore,
} from "../stores/guiUpdateStore";

const mockGetCurrentProject = vi.fn();
const mockGetProjects = vi.fn();
const mockSetCurrentProject = vi.fn();
const mockInitializeProject = vi.fn();

vi.mock("../bindings", () => ({
  commands: {
    getCurrentProject: (...args: unknown[]) => mockGetCurrentProject(...args),
    getProjects: (...args: unknown[]) => mockGetProjects(...args),
    setCurrentProject: (...args: unknown[]) => mockSetCurrentProject(...args),
    initializeProject: (...args: unknown[]) => mockInitializeProject(...args),
    getCurrentProjectPath: () => Promise.resolve({ status: "ok", data: null }),
  },
}));

const mockOpenDialog = vi.fn();
vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: (...args: unknown[]) => mockOpenDialog(...args),
}));

const mockResetProjectScopedStores = vi.fn();
vi.mock("../stores", () => ({
  selectProjectScope: () => mockResetProjectScopedStores(),
}));

vi.mock("../hooks/useLocalChat", () => ({
  useOpenChat: () => vi.fn(),
}));

function LocationDisplay() {
  const loc = useLocation();
  return <div data-testid="loc">{loc.pathname}</div>;
}

describe("Sidebar Traces nav", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    mockGetCurrentProject.mockResolvedValue({ status: "ok", data: null });
    mockGetProjects.mockResolvedValue({ status: "ok", data: [] });
    mockSetCurrentProject.mockResolvedValue({ status: "ok", data: { scope: { project_id: "project-b", connection_id: "account" }, same_connection: true } });
    resetGuiUpdateState();
  });

  it("renders the primary nav routes in navigation order and marks the active page", () => {
    render(
      <MemoryRouter initialEntries={["/tasks"]}>
        <Sidebar />
      </MemoryRouter>
    );

    const nav = screen.getByRole("navigation", { name: "Main navigation" });
    const shortcuts = Array.from(nav.querySelectorAll("[aria-keyshortcuts]"));
    expect(
      shortcuts.map((item) => item.getAttribute("aria-keyshortcuts"))
    ).toEqual(["Meta+1", "Meta+2", "Meta+3", "Meta+4", "Meta+5"]);
    expect(within(nav).getAllByRole("link").map((link) => link.getAttribute("href"))).toEqual([
      "/tasks",
      "/artifacts",
      "/daemons",
      "/design",
    ]);
    expect(within(nav).getByRole("button", { name: "Chat" })).toBeVisible();
    expect(within(nav).getByRole("link", { name: "Tasks" })).toHaveAttribute(
      "aria-current",
      "page"
    );
    expect(screen.getByRole("link", { name: "Settings" })).toBeVisible();
  });

  it("renders a Daemons nav link pointing at the account-scoped fleet route", () => {
    render(
      <MemoryRouter initialEntries={["/tasks"]}>
        <Sidebar />
      </MemoryRouter>
    );

    const link = screen.getByTestId("sidebar-nav-daemons");
    expect(link).toHaveAttribute("href", "/daemons");
    expect(link).toHaveAttribute("aria-label", "Daemons");
  });

  it("toggles the review-gallery icons with ⌃⌥⌘⇧G", async () => {
    const user = userEvent.setup();
    render(
      <MemoryRouter initialEntries={["/tasks"]}>
        <Sidebar />
      </MemoryRouter>
    );
    const galleries = [
      ["sidebar-nav-gallery-thinking-lines", "/galleries/thinking-lines"],
    ] as const;
    for (const [id] of galleries)
      expect(screen.queryByTestId(id)).not.toBeInTheDocument();

    // a partial chord does nothing
    await user.keyboard("{Control>}{Alt>}{Shift>}G{/Shift}{/Alt}{/Control}");
    for (const [id] of galleries)
      expect(screen.queryByTestId(id)).not.toBeInTheDocument();

    const chord =
      "{Control>}{Alt>}{Meta>}{Shift>}G{/Shift}{/Meta}{/Alt}{/Control}";
    await user.keyboard(chord);
    for (const [id, href] of galleries)
      expect(screen.getByTestId(id)).toHaveAttribute("href", href);

    await user.keyboard(chord);
    for (const [id] of galleries)
      expect(screen.queryByTestId(id)).not.toBeInTheDocument();
  });

  it("shows the Settings badge when a GUI update is available", () => {
    useGuiUpdateStore.setState({
      ...useGuiUpdateStore.getState(),
      available: {
        channel: "release",
        currentVersion: "0.1.0",
        version: "0.2.0",
      },
      status: "available",
    });

    render(
      <MemoryRouter initialEntries={["/tasks"]}>
        <Sidebar />
      </MemoryRouter>
    );

    expect(
      screen.getByTestId("sidebar-nav-settings-badge")
    ).toBeInTheDocument();
  });
});

describe("Sidebar project switcher", () => {
  const gammaResult = {
    status: "ok",
    data: {
      slug: "gamma",
      project_id: "id",
      project_name: "gamma",
      path: "/Users/dev/code/gamma",
      project_created: true,
    },
  };

  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    // A project is loaded so the avatar (and switcher) renders.
    mockGetCurrentProject.mockResolvedValue({
      status: "ok",
      data: "/Users/dev/code/alpha",
    });
    mockGetProjects.mockResolvedValue({
      status: "ok",
      data: [
        { slug: "alpha", path: "/Users/dev/code/alpha" },
        { slug: "beta", path: "/Users/dev/code/beta" },
      ],
    });
    mockSetCurrentProject.mockResolvedValue({ status: "ok", data: { scope: { project_id: "project-b", connection_id: "account" }, same_connection: true } });
    mockInitializeProject.mockResolvedValue(gammaResult);
  });

  async function openSwitcher(user: ReturnType<typeof userEvent.setup>) {
    const avatar = await screen.findByTestId("sidebar-project-avatar");
    await user.click(avatar);
    await screen.findByRole("dialog", { name: "Switch project" });
  }

  function renderSidebar() {
    render(
      <MemoryRouter initialEntries={["/tasks"]}>
        <Sidebar />
        <Routes>
          <Route path="*" element={<LocationDisplay />} />
        </Routes>
      </MemoryRouter>
    );
  }

  it("clicking a non-active project switches the active project and navigates to root in place", async () => {
    const originalLocation = window.location;
    const assignSpy = vi.fn();
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { ...originalLocation, assign: assignSpy },
    });

    try {
      const user = userEvent.setup();
      renderSidebar();
      await openSwitcher(user);

      await user.click(await screen.findByTestId("sidebar-project-entry-beta"));

      await waitFor(() => {
        expect(mockSetCurrentProject).toHaveBeenCalledTimes(1);
      });
      expect(mockSetCurrentProject).toHaveBeenCalledWith("beta");
      expect(mockResetProjectScopedStores).toHaveBeenCalledTimes(1);
      await waitFor(() => {
        expect(
          screen.queryByRole("dialog", { name: "Switch project" })
        ).not.toBeInTheDocument();
      });
      expect(assignSpy).not.toHaveBeenCalled();
      expect(screen.getByTestId("loc")).toHaveTextContent(/^\/$/);
    } finally {
      Object.defineProperty(window, "location", {
        configurable: true,
        value: originalLocation,
      });
    }
  });

  it("clicking the currently-active project does not switch or navigate, just closes", async () => {
    const user = userEvent.setup();
    renderSidebar();
    await openSwitcher(user);

    const activeEntry = await screen.findByTestId(
      "sidebar-project-entry-alpha"
    );
    expect(activeEntry).toHaveTextContent("✓");

    await user.click(activeEntry);

    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "Switch project" })
      ).not.toBeInTheDocument();
    });
    expect(mockSetCurrentProject).not.toHaveBeenCalled();
    expect(mockResetProjectScopedStores).not.toHaveBeenCalled();
    expect(screen.getByTestId("loc")).toHaveTextContent("/tasks");
  });

  it("shows a switch failure and lets the user retry from the same popover", async () => {
    const user = userEvent.setup();
    mockSetCurrentProject.mockRejectedValueOnce(
      new Error("Switch unavailable")
    );
    renderSidebar();
    await openSwitcher(user);
    const target = await screen.findByRole("button", { name: /beta/i });
    await user.click(target);
    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Switch unavailable"
    );
    await user.click(target);
    expect(mockSetCurrentProject).toHaveBeenCalledTimes(2);
  });

  it("initializes and selects an added project without a linking dialog or progress UI", async () => {
    const originalLocation = window.location;
    const assignSpy = vi.fn();
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { ...originalLocation, assign: assignSpy },
    });
    const user = userEvent.setup();
    mockOpenDialog.mockResolvedValue("/Users/dev/code/gamma");
    let resolveInitialization!: (value: unknown) => void;
    mockInitializeProject.mockReturnValue(
      new Promise((resolve) => {
        resolveInitialization = resolve;
      })
    );
    try {
      renderSidebar();
      await openSwitcher(user);

      await user.click(await screen.findByTestId("sidebar-add-project"));

      expect(mockOpenDialog).toHaveBeenCalledWith(
        expect.objectContaining({ directory: true, multiple: false })
      );
      expect(
        screen.getByRole("dialog", { name: "Switch project" })
      ).toBeInTheDocument();
      expect(screen.getByTestId("sidebar-add-project")).toHaveTextContent(
        "Adding project…"
      );
      expect(
        screen.queryByTestId("add-project-dialog")
      ).not.toBeInTheDocument();
      expect(screen.queryByText(/skill/i)).not.toBeInTheDocument();
      await waitFor(() => {
        expect(mockInitializeProject).toHaveBeenCalledWith(
          "/Users/dev/code/gamma",
          null
        );
      });

      await act(async () => {
        resolveInitialization(gammaResult);
      });

      expect(mockSetCurrentProject).toHaveBeenCalledWith("gamma");
      expect(mockResetProjectScopedStores).toHaveBeenCalledTimes(1);
      expect(assignSpy).not.toHaveBeenCalled();
      expect(screen.getByTestId("loc")).toHaveTextContent(/^\/$/);
      expect(
        screen.queryByRole("dialog", { name: "Switch project" })
      ).not.toBeInTheDocument();
    } finally {
      Object.defineProperty(window, "location", {
        configurable: true,
        value: originalLocation,
      });
    }
  });

  it("shows initialization errors inline without selecting and allows retry", async () => {
    const originalLocation = window.location;
    const assignSpy = vi.fn();
    Object.defineProperty(window, "location", {
      configurable: true,
      value: { ...originalLocation, assign: assignSpy },
    });
    const user = userEvent.setup();
    mockOpenDialog.mockResolvedValue("/Users/dev/code/gamma");
    mockInitializeProject
      .mockResolvedValueOnce({
        status: "error",
        error: { message: "Sacrum is unavailable" },
      })
      .mockResolvedValueOnce(gammaResult);
    try {
      renderSidebar();
      await openSwitcher(user);

      await user.click(await screen.findByTestId("sidebar-add-project"));

      expect(
        await screen.findByTestId("sidebar-add-project-error")
      ).toHaveTextContent("Sacrum is unavailable");
      expect(mockSetCurrentProject).not.toHaveBeenCalled();
      expect(mockResetProjectScopedStores).not.toHaveBeenCalled();
      expect(assignSpy).not.toHaveBeenCalled();

      await user.click(screen.getByTestId("sidebar-add-project-retry"));

      await waitFor(() => {
        expect(mockInitializeProject).toHaveBeenCalledTimes(2);
        expect(mockSetCurrentProject).toHaveBeenCalledWith("gamma");
      });
      expect(mockResetProjectScopedStores).toHaveBeenCalledTimes(1);
      expect(assignSpy).not.toHaveBeenCalled();
      expect(screen.getByTestId("loc")).toHaveTextContent(/^\/$/);
    } finally {
      Object.defineProperty(window, "location", {
        configurable: true,
        value: originalLocation,
      });
    }
  });

  it("surfaces project selection failures without resetting or reloading", async () => {
    const user = userEvent.setup();
    mockOpenDialog.mockResolvedValue("/Users/dev/code/gamma");
    mockSetCurrentProject.mockResolvedValue({
      status: "error",
      error: { message: "Could not select gamma" },
    });
    renderSidebar();
    await openSwitcher(user);

    await user.click(await screen.findByTestId("sidebar-add-project"));

    expect(
      await screen.findByTestId("sidebar-add-project-error")
    ).toHaveTextContent("Could not select gamma");
    expect(mockInitializeProject).toHaveBeenCalledTimes(1);
    expect(mockSetCurrentProject).toHaveBeenCalledWith("gamma");
    expect(mockResetProjectScopedStores).not.toHaveBeenCalled();
  });

  it("clicking the avatar while the switcher is open closes it (toggle)", async () => {
    const user = userEvent.setup();
    renderSidebar();
    const avatar = await screen.findByTestId("sidebar-project-avatar");

    await user.click(avatar);
    expect(
      await screen.findByRole("dialog", { name: "Switch project" })
    ).toBeInTheDocument();

    await user.click(avatar);
    await waitFor(() => {
      expect(
        screen.queryByRole("dialog", { name: "Switch project" })
      ).not.toBeInTheDocument();
    });
  });
});

describe("Sidebar rail chrome", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    mockGetCurrentProject.mockResolvedValue({ status: "ok", data: null });
    mockGetProjects.mockResolvedValue({ status: "ok", data: [] });
  });

  function renderSidebar() {
    render(
      <MemoryRouter initialEntries={["/design"]}>
        <Sidebar />
      </MemoryRouter>
    );
  }

  it("omits the rail connection label and dot", () => {
    renderSidebar();
    expect(
      screen.queryByTestId("rail-connection-status")
    ).not.toBeInTheDocument();
    expect(screen.queryByTestId("rail-connection-dot")).not.toBeInTheDocument();
  });
});

describe("Sidebar rail destinations", () => {
  function renderAt(path: string) {
    return render(
      <MemoryRouter initialEntries={[path]}>
        <Sidebar />
        <LocationDisplay />
      </MemoryRouter>
    );
  }

  function openExpandedChat() {
    act(() => {
      useChatStore.setState({ panelOpen: true });
      useShellStore.setState({ chatPanelPresentation: "expanded" });
    });
  }

  const chatView = () => ({
    panelOpen: useChatStore.getState().panelOpen,
    presentation: useShellStore.getState().chatPanelPresentation,
  });

  beforeEach(() => {
    mockGetCurrentProject.mockResolvedValue({ status: "ok", data: null });
    mockGetProjects.mockResolvedValue({ status: "ok", data: [] });
    useChatStore.setState({ panelOpen: false });
    useShellStore.setState({ chatPanelPresentation: "compact" });
  });

  it.each([
    ["1", "/tasks"],
    ["2", "/artifacts"],
    ["3", "/daemons"],
    ["4", "/design"],
  ])("⌘%s hides the expanded chat and shows %s full width", async (key, route) => {
    const user = userEvent.setup();
    renderAt("/settings");
    openExpandedChat();

    await user.keyboard(`{Meta>}${key}{/Meta}`);

    expect(screen.getByTestId("loc")).toHaveTextContent(route);
    expect(chatView()).toEqual({ panelOpen: false, presentation: "suspended" });
  });

  it("⌘5 brings the suspended chat back expanded and marks Chat as current", async () => {
    const user = userEvent.setup();
    renderAt("/tasks");
    openExpandedChat();

    await user.keyboard("{Meta>}1{/Meta}");
    await user.keyboard("{Meta>}5{/Meta}");

    expect(chatView()).toEqual({ panelOpen: true, presentation: "expanded" });
    expect(screen.getByTestId("sidebar-nav-chat")).toHaveAttribute("aria-current", "page");
    expect(screen.getByTestId("sidebar-nav-tasks")).toHaveAttribute("aria-current", "false");
  });

  it("⌘, opens Settings and hides the chat", () => {
    renderAt("/tasks");
    openExpandedChat();

    fireEvent.keyDown(window, { key: ",", code: "Comma", metaKey: true });

    expect(screen.getByTestId("loc")).toHaveTextContent("/settings");
    expect(chatView().panelOpen).toBe(false);
  });

  it("clicking the current page from the expanded chat hides the chat", async () => {
    const user = userEvent.setup();
    renderAt("/tasks");
    openExpandedChat();

    await user.click(screen.getByTestId("sidebar-nav-tasks"));

    expect(chatView()).toEqual({ panelOpen: false, presentation: "suspended" });
  });

  it("ignores rail shortcuts while a dialog is open", async () => {
    const user = userEvent.setup();
    renderAt("/tasks");
    render(<div role="dialog" aria-modal="true" />);

    await user.keyboard("{Meta>}2{/Meta}");

    expect(screen.getByTestId("loc")).toHaveTextContent("/tasks");
  });
});

