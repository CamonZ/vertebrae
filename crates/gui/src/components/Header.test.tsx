import { required } from "../test/required";
import { useUIStore } from "../stores/uiStore";
import { afterEach, describe, expect, it, vi } from "vitest";
import { act } from "@testing-library/react";
import { render, screen } from "../test/test-utils";
import { Header } from "./Header";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { setConversationScope } from "../stores/projectSelection";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";

type ShellState = ReturnType<typeof useUIStore.getState>["chrome"];

function setShell(state: Partial<ShellState>) {
  act(() => {
    useUIStore.setState({ chrome: { ...useUIStore.getState().chrome, ...state } });
  });
}

function openChats(ids: string[]) {
  const sessions = Object.fromEntries(ids.map((id) => [id, {
    id, label: id, title: `Chat ${id}`, messages: [], status: "open",
    harness: "claude", backendSessionId: null, providerResumeId: null,
  } as ChatSession]));
  const order = ids.map((id) => ({ id: `pane-${id}`, sessionId: id }));

  act(() => {
    useChatStore.setState({ sessions, paneLayout: { order, activeId: order[0]?.id ?? null } });
  });
}

vi.mock("../hooks/useCurrentProject", () => ({
  useCurrentProject: () => ({ name: "sacrum", path: "/code/sacrum" }),
}));

function showChatPage() {
  setShell({ chatPanelPresentation: "expanded" });
  act(() => {
    useChatStore.setState({ panelOpen: true });
  });
}

afterEach(() => {
  window.history.pushState({}, "", "/");
  setShell({ headerActions: null, chatPanelPresentation: "compact" });
  act(() => { setConversationScope("project"); });
  act(() => {
    useChatStore.setState({ panelOpen: false, sessions: {}, paneLayout: EMPTY_WORKSPACE });
  });
});

const breadcrumb = () =>
  ["topbar-breadcrumb-project", "topbar-page-project", "topbar-page"].flatMap(
    (id) => screen.queryByTestId(id)?.textContent.replace("›", "") ?? []
  );

const following = (a: Element, b: Element) =>
  (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0;

describe("Header (title bar)", () => {
  it("renders the app icon as the brand mark", () => {
    render(<Header />);

    const brand = screen.getByTestId("topbar-brand");
    expect(brand.tagName).toBe("IMG");
    expect(brand).toHaveAttribute("alt", "Vertebrae");
  });

  it("lays out icon, project and page, the side chat's tab, drag gap, then actions beside a page", () => {
    window.history.pushState({}, "", "/artifacts");
    openChats(["a", "b"]);
    act(() => {
      useChatStore.setState({ panelOpen: true });
    });
    render(<Header />);

    const sequence = [
      screen.getByTestId("topbar-brand"),
      screen.getByTestId("topbar-breadcrumb-project"),
      screen.getByTestId("topbar-page"),
      screen.getByRole("tablist", { name: "Open chats" }),
      screen.getByTestId("topbar-drag-gap"),
      screen.getByTestId("topbar-activity"),
    ];
    sequence.slice(1).forEach((node, index) => { expect(following(required(sequence[index]), node)).toBe(true); });

    expect(screen.getByTestId("topbar-page")).toHaveTextContent("Artifacts");
    expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Chat a"]);
    expect(screen.getByRole("button", { name: "1 more open chat" })).toBeVisible();
  });

  it.each([
    ["/tasks", "Tasks", true],
    ["/artifacts", "Artifacts", true],
    ["/reviews/new", "Reviews", true],
    ["/daemons", "Daemons", true],
    ["/attention", "Attention", true],
    ["/design", "Workflows", true],
    ["/settings", "Settings", false],
  ])("names the project %s reads from under All projects", (route, label, projectScoped) => {
    window.history.pushState({}, "", route);
    render(<Header />);
    expect(breadcrumb()).toEqual(["sacrum", label]);

    act(() => { setConversationScope("all"); });

    expect(breadcrumb()).toEqual(
      projectScoped ? ["All projects", "sacrum", label] : ["All projects", label]
    );
  });

  it("shows every tab and no page name on the chat page", () => {
    window.history.pushState({}, "", "/artifacts");
    openChats(["a", "b"]);
    showChatPage();
    render(<Header />);

    expect(screen.getAllByRole("tab").map((tab) => tab.textContent)).toEqual(["Chat a", "Chat b"]);
    expect(screen.queryByTestId("topbar-page")).toBeNull();
  });

  it("keeps the window draggable from its own surface and the gap before the actions", () => {
    render(<Header />);

    expect(screen.getByRole("banner")).toHaveAttribute("data-tauri-drag-region");
    expect(screen.getByTestId("topbar-drag-gap")).toHaveAttribute("data-tauri-drag-region");
    expect(screen.getByTestId("topbar-drag-gap")).toHaveClass("shrink-0");
  });

  it("hides page actions, but not the tabs, while the full-window chat is shown", () => {
    openChats(["a"]);
    setShell({ headerActions: <span data-testid="page-action">3 running</span> });
    showChatPage();
    render(<Header />);

    expect(screen.queryByTestId("page-action")).not.toBeInTheDocument();
    expect(screen.getByRole("tab", { name: /^Chat a/ })).toBeVisible();
  });

  it("renders page-contributed headerActions inside the activity slot", () => {
    setShell({
      headerActions: <span data-testid="page-action">3 running</span>,
    });
    render(<Header />);

    const activity = screen.getByTestId("topbar-activity");
    const action = screen.getByTestId("page-action");
    expect(action.textContent).toBe("3 running");
    expect(activity).toContainElement(action);
  });
});
