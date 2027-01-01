import { useUIStore } from "../stores/uiStore";
import { describe, expect, it, vi, beforeEach } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, fireEvent, render as renderBare, screen, waitFor, within } from "@testing-library/react";
import type { ReactElement } from "react";
import { MemoryRouter, useLocation } from "react-router-dom";
import userEvent from "@testing-library/user-event";
import { Sidebar } from "./Sidebar";
import { useChatStore } from "../stores/chatStore";
import { commands } from "../bindings";
import { UPDATE_STATUS_KEY } from "../hooks/useAppUpdate";
import {
  resetLocalBackendUpdateState,
  useLocalBackendUpdateStore,
} from "../stores/localBackendUpdateStore";
import { OFFER, updateStatus } from "../test/updateStatus";

const updateStatusMock = vi.spyOn(commands, "updateStatus");

vi.mock("../hooks/useLocalChat", () => ({
  useOpenChat: () => vi.fn(),
}));

let queryClient: QueryClient;

function render(ui: ReactElement) {
  queryClient = new QueryClient();
  return renderBare(ui, {
    wrapper: ({ children }) => (
      <QueryClientProvider client={queryClient}>{children}</QueryClientProvider>
    ),
  });
}

function LocationDisplay() {
  const loc = useLocation();
  return <div data-testid="loc">{loc.pathname}</div>;
}

describe("Sidebar Traces nav", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
    resetLocalBackendUpdateState();
    updateStatusMock.mockResolvedValue({ status: "ok", data: updateStatus() });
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
    ).toEqual(["Meta+1", "Meta+2", "Meta+3", "Meta+4", "Meta+5", "Meta+6"]);
    expect(
      within(nav)
        .getAllByRole("link")
        .map((link) => link.getAttribute("href"))
    ).toEqual(["/attention", "/tasks", "/artifacts", "/design", "/reviews", "/daemons"]);
    expect(within(nav).getByRole("button", { name: "Conversations" })).toBeVisible();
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

  it.each([
    ["nothing is new", updateStatus(), false],
    ["a release is available", updateStatus({ available: OFFER }), true],
    [
      "an update installs without the user",
      updateStatus({
        available: OFFER,
        progress: { state: "installing", version: OFFER.version },
      }),
      false,
    ],
  ])("marks Settings when the user is needed: %s", async (_, status, marked) => {
    updateStatusMock.mockResolvedValue({ status: "ok", data: status });
    render(
      <MemoryRouter initialEntries={["/tasks"]}>
        <Sidebar />
      </MemoryRouter>
    );

    await waitFor(() => {
      expect(queryClient.getQueryData(UPDATE_STATUS_KEY)).toEqual(status);
    });
    await act(async () => {});
    expect(screen.queryAllByTestId("sidebar-nav-settings-badge")).toHaveLength(
      marked ? 1 : 0
    );
  });

  it("marks Settings when a backend update is available", () => {
    useLocalBackendUpdateStore.setState({
      update: {
        channel: "release",
        currentImageRef: "current",
        currentImageCreatedAt: null,
        version: "0.4.0",
        build: "b",
        imageRef: "next",
        generatedAt: null,
      },
    });
    render(
      <MemoryRouter initialEntries={["/tasks"]}>
        <Sidebar />
      </MemoryRouter>
    );
    expect(screen.getByTestId("sidebar-nav-settings-badge")).toBeInTheDocument();
  });
});

describe("Sidebar rail chrome", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    window.localStorage.clear();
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
      useUIStore.getState().setChatPanelPresentation("expanded");
    });
  }

  const chatView = () => ({
    panelOpen: useChatStore.getState().panelOpen,
    presentation: useUIStore.getState().chrome.chatPanelPresentation,
  });

  beforeEach(() => {
    useChatStore.setState({ panelOpen: false });
    useUIStore.getState().setChatPanelPresentation("compact");
  });

  it.each([
    ["1", "/attention"],
    ["2", "/tasks"],
    ["3", "/artifacts"],
    ["4", "/design"],
  ])(
    "⌘%s hides the expanded chat and shows %s full width",
    async (key, route) => {
      const user = userEvent.setup();
      renderAt("/settings");
      openExpandedChat();

      await user.keyboard(`{Meta>}${key}{/Meta}`);

      expect(screen.getByTestId("loc")).toHaveTextContent(route);
      expect(chatView()).toEqual({
        panelOpen: false,
        presentation: "suspended",
      });
    }
  );

  it("⌘5 brings the suspended chat back expanded and marks Conversations as current", async () => {
    const user = userEvent.setup();
    renderAt("/tasks");
    openExpandedChat();

    await user.keyboard("{Meta>}2{/Meta}");
    await user.keyboard("{Meta>}5{/Meta}");

    expect(chatView()).toEqual({ panelOpen: true, presentation: "expanded" });
    expect(screen.getByTestId("sidebar-nav-chat")).toHaveAttribute(
      "aria-current",
      "page"
    );
    expect(screen.getByTestId("sidebar-nav-tasks")).toHaveAttribute(
      "aria-current",
      "false"
    );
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
