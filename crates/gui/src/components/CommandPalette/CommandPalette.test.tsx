import { usePreferencesStore } from "../../stores/preferencesStore";
import { useUIStore } from "../../stores/uiStore";
import { replaceSessions } from "../../query/localChatSessionQueries";
import { useRef } from "react";
import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { MemoryRouter, Route, Routes, useLocation } from "react-router-dom";
import { CommandPalette } from "./CommandPalette";
import {
  isPaletteShortcut,
  paletteChatEntries,
  type PaletteItem,
} from "./paletteModel";
import { chatNumberHint } from "../ChatWindow/chatTabs";
import { contextScope, usePaletteScope } from "./paletteScopes";
import { useChatStore } from "../../stores/chatStore";

vi.mock("../../hooks/useWorkflows", () => ({
  useWorkflows: () => ({
    workflows: [
      {
        id: "aaaaaaaa-0000-0000-0000-000000000000",
        name: "Implement",
        factory_name: "Delivery",
      },
      {
        id: "bbbbbbbb-0000-0000-0000-000000000000",
        name: "Inspect",
        factory_name: "Review",
      },
    ],
  }),
}));

vi.mock("../../hooks/useTasks", () => ({
  useTasks: () => ({
    tasks: [
      {
        id: "eeeeeeee-0000-0000-0000-000000000000",
        title: "Workspace epic",
        level: "epic",
        parent_id: null,
      },
      {
        id: "df875b15-de5c-47b4-9d13-9e967b2487ea",
        title: "GUI clean-up pass",
        level: "ticket",
        parent_id: "eeeeeeee-0000-0000-0000-000000000000",
        tags: ["design"],
        description: "Hearth chrome reduction",
      },
      {
        id: "11111111-2222-3333-4444-555555555555",
        title: "Unrelated chore",
        level: "task",
      },
    ],
  }),
}));

function LocationProbe() {
  const location = useLocation();
  return <div data-testid="location">{location.pathname}</div>;
}

function renderPalette(path = "/tasks") {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <CommandPalette />
      <Routes>
        <Route path="*" element={<LocationProbe />} />
      </Routes>
    </MemoryRouter>
  );
}

function openPalette() {
  fireEvent.keyDown(window, { key: "k", metaKey: true });
  return screen.getByRole("dialog", { name: "Command palette" });
}

function type(value: string) {
  fireEvent.change(screen.getByTestId("command-palette-input"), {
    target: { value },
  });
}

describe("CommandPalette", () => {
  it.each(["atlas", "atl"])(
    "completes destination %s and executes once on Return",
    async (slug) => {
      const run = vi.fn();
      const wrong = vi.fn();
      const item: PaletteItem = {
        id: "move",
        scope: "chat",
        label: "Move to project",
        run: wrong,
        argument: {
          placeholder: "Search projects",
          heading: "Destination project",
          verb: "move",
          load: () =>
            Promise.resolve(
              ["atlas-docs", "harbor", "atlas"].map(
                (name): PaletteItem => ({
                  id: name,
                  scope: "chat",
                  label: name,
                  run: name === "atlas" ? run : wrong,
                })
              )
            ),
        },
      };
      renderPalette();
      act(() => {
        useUIStore
          .getState()
          .openPalette("chat", [contextScope("chat", [item])]);
      });
      type("move to project " + (slug === "atl" ? "" : slug));
      const input = screen.getByTestId("command-palette-input");
      await screen.findByRole("option", { name: "atlas" });
      expect(screen.getByText("Move to project")).toBeVisible();
      if (slug === "atl") {
        expect(
          screen.getAllByRole("option").map((row) => row.textContent)
        ).toEqual(["atlas", "atlas-docs", "harbor"]);
        fireEvent.keyDown(input, { key: "Enter" });
        expect(run).not.toHaveBeenCalled();
        type(slug);
      }
      expect(screen.queryByText("harbor")).toBeNull();
      if (slug === "atl") {
        fireEvent.keyDown(input, { key: "Tab" });
        expect(input).toHaveValue("atlas");
      }
      fireEvent.keyDown(input, { key: "Enter" });
      await act(async () => {
        await Promise.resolve();
      });
      expect(run).toHaveBeenCalledOnce();
      expect(wrong).not.toHaveBeenCalled();
      expect(screen.queryByRole("dialog")).toBeNull();
    }
  );

  it("matches choices by any part of their name or detail and hides the scope tabs", async () => {
    const item: PaletteItem = {
      id: "move",
      scope: "chat",
      label: "Move to project",
      run: vi.fn(),
      argument: {
        placeholder: "Search projects by name or folder…",
        heading: "Move from atlas to",
        verb: "move",
        load: () =>
          Promise.resolve(
            (
              [
                ["atlas-docs", "~/work/atlas-docs"],
                ["harbor", "~/clients/harbor"],
              ] as const
            ).map(
              ([label, detail]): PaletteItem => ({
                id: label,
                scope: "chat",
                label,
                detail,
                run: vi.fn(),
              })
            )
          ),
      },
    };
    renderPalette();
    act(() => {
      useUIStore
        .getState()
        .openPalette("chat", [contextScope("chat", [item])]);
    });
    type("Move to project docs");
    await screen.findByRole("option", { name: /atlas-docs/ });
    expect(screen.queryByRole("option", { name: /harbor/ })).toBeNull();
    expect(screen.getByRole("group", { name: "Move from atlas to" })).toBeVisible();
    expect(screen.queryByRole("tablist", { name: "Palette scope" })).toBeNull();

    type("clients");
    await screen.findByRole("option", { name: /harbor/ });
  });

  beforeEach(() => {
    replaceSessions({}, true);
    useUIStore.getState().resetEntityPanel();
    useUIStore.getState().closePalette();
    useChatStore.setState({
      sessions: {},
      paneLayout: { order: [], activeId: null },
    });
  });

  it("offers a surface's own items under a Files tab for one opening", () => {
    const run = vi.fn();
    renderPalette("/tasks");
    act(() =>
      useUIStore.getState().openPalette("files", [
        {
          id: "files",
          label: "Files",
          items: [
            {
              id: "files-first",
              scope: "files",
              label: "First file",
              access: "palette-only",
              run,
            },
          ],
        },
      ])
    );
    expect(
      screen.getByRole("option", { name: /First file/ })
    ).toHaveTextContent("palette only");
    expect(screen.getByRole("tab", { name: "Files" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
    fireEvent.keyDown(screen.getByTestId("command-palette-input"), {
      key: "Enter",
    });
    expect(run).toHaveBeenCalled();
    expect(useUIStore.getState().overlay.kind).toBe("none");

    openPalette();
    expect(screen.queryByRole("tab", { name: "Files" })).toBeNull();
  });

  it("lists Switch project with its ⌘O key and hands over to the project switcher", () => {
    useUIStore.getState().closeSwitcher();
    renderPalette("/tasks");
    openPalette();

    type("switch project");

    expect(
      screen.getByRole("option", { name: /Switch project/ })
    ).toHaveTextContent("⌘O");
    fireEvent.keyDown(screen.getByTestId("command-palette-input"), {
      key: "Enter",
    });
    expect(
      screen.queryByRole("dialog", { name: "Command palette" })
    ).toBeNull();
    expect(useUIStore.getState().overlay.kind === "project_switcher").toBe(true);
  });

  it("opens on '/' scoped to tasks on task pages, but not while typing", () => {
    renderPalette("/tasks");
    const field = document.createElement("input");
    document.body.appendChild(field);
    field.focus();
    fireEvent.keyDown(field, { key: "/" });
    expect(screen.queryByRole("dialog")).toBeNull();
    field.remove();

    fireEvent.keyDown(window, { key: "/" });
    expect(screen.getByRole("tab", { name: "Tasks" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
  });

  it("opens on '/' with every scope outside task pages", () => {
    renderPalette("/settings");
    fireEvent.keyDown(window, { key: "/" });
    expect(screen.getByRole("tab", { name: "All" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
  });

  it("opens workflows inside their factory and scopes '/' to workflows on the atlas", () => {
    renderPalette("/design");
    fireEvent.keyDown(window, { key: "/" });
    expect(screen.getByRole("tab", { name: "Workflows" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
    expect(
      document.getElementById("palette-option-factory-Delivery")
    ).not.toBeNull();
    fireEvent.click(screen.getByRole("option", { name: /Implement/ }));
    expect(useUIStore.getState().project.factoryName).toBe("Delivery");
    expect(useUIStore.getState().project.selection).toMatchObject({
      type: "workflow",
      workflowId: "aaaaaaaa-0000-0000-0000-000000000000",
    });
    expect(screen.getByTestId("location")).toHaveTextContent("/design");
  });

  it.each([
    { factory: "Delivery", panelStaysOpen: true },
    { factory: "Review", panelStaysOpen: false },
  ])(
    "opens the $factory factory and keeps the open workflow only if it belongs there",
    ({ factory, panelStaysOpen }) => {
      useUIStore.getState().openWorkflow("aaaaaaaa-0000-0000-0000-000000000000");
      renderPalette("/design");

      fireEvent.keyDown(window, { key: "/" });
      fireEvent.click(screen.getByRole("option", { name: new RegExp(`^${factory}`) }));

      const { factoryName, selection } = useUIStore.getState().project;
      expect(factoryName).toBe(factory);
      expect(selection !== null).toBe(panelStaysOpen);
    }
  );

  it("finds saved chats by their linked ticket and opens them as a new tab", () => {
    replaceSessions(
      {
        "chat-1": {
          id: "chat-1",
          messages: [],
          status: "open",
          harness: "claude",
          backendSessionId: null,
          providerResumeId: null,
          label: "Chat",
          title: "Palette polish",
          association: { ticketId: "df875b15-de5c-47b4-9d13-9e967b2487ea" },
          hasUserMessage: true,
          updatedAt: "2026-11-15T10:00:00Z",
        },
      },
      true
    );
    renderPalette();
    openPalette();
    type("clean-up");
    const option = screen.getByRole("option", { name: /Palette polish/ });
    expect(option).toHaveTextContent("GUI clean-up pass");
    fireEvent.click(option);
    const state = useChatStore.getState();
    expect(state.paneLayout.order).toMatchObject([{ sessionId: "chat-1" }]);
    expect(state.activeSessionId).toBe("chat-1");
    expect(state.panelOpen).toBe(true);
  });

  it("opens with ⌘K, focuses search, and closes with Escape", () => {
    renderPalette();
    expect(screen.queryByRole("dialog")).toBeNull();
    const dialog = openPalette();
    expect(screen.getByTestId("command-palette-input")).toHaveFocus();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("toggles closed when ⌘K is pressed again, handing focus back", () => {
    const field = document.createElement("textarea");
    document.body.appendChild(field);
    field.focus();
    renderPalette();
    openPalette();
    expect(field).not.toHaveFocus();
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(field).toHaveFocus();
    field.remove();
  });

  it("navigates to a page with the keyboard", () => {
    renderPalette();
    const dialog = openPalette();
    type("artifacts");
    const option = screen.getByRole("option", { name: /^Artifacts/ });
    expect(option).toHaveAttribute("aria-selected", "true");
    expect(option).toHaveTextContent("⌘3");
    fireEvent.keyDown(dialog, { key: "Enter" });
    expect(screen.getByTestId("location")).toHaveTextContent("/artifacts");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it.each(["review", "branch", "diff"])("finds New review by '%s'", (query) => {
    renderPalette();
    openPalette();
    type(query);
    expect(screen.getByRole("option", { name: "New review" })).toBeVisible();
  });

  it("opens the speech model page from Set up dictation", () => {
    renderPalette();
    openPalette();
    type("dictation");
    fireEvent.click(screen.getByRole("option", { name: "Set up dictation" }));
    expect(screen.getByTestId("location")).toHaveTextContent("/settings/parakeet");
  });

  it("narrows results with scope tabs and Tab cycles scopes", () => {
    renderPalette();
    const dialog = openPalette();
    fireEvent.click(screen.getByRole("tab", { name: "Actions" }));
    expect(screen.queryByRole("option", { name: "Artifacts" })).toBeNull();
    expect(
      screen.getByRole("option", { name: "Theme: Light" })
    ).toBeInTheDocument();
    fireEvent.keyDown(dialog, { key: "Tab" });
    expect(screen.getByRole("tab", { name: "All" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
  });

  it("runs app actions such as switching theme", () => {
    renderPalette();
    openPalette();
    type("theme light");
    fireEvent.click(screen.getByRole("option", { name: "Theme: Light" }));
    expect(usePreferencesStore.getState().theme).toBe("light");
  });

  it("sets a named text-size preset from the launcher", () => {
    renderPalette();
    openPalette();
    type("font size larger");
    fireEvent.click(screen.getByRole("option", { name: /Text size: Larger/ }));
    expect(usePreferencesStore.getState().textSize).toBe("larger");
  });

  it("sets a custom text-size percentage from the launcher", () => {
    renderPalette();
    openPalette();
    type("font size 112%");
    fireEvent.click(screen.getByRole("option", { name: "Text size: 112%" }));
    expect(usePreferencesStore.getState().textSize).toBe(112);
  });

  it("shows an empty state when nothing matches", () => {
    renderPalette();
    openPalette();
    type("zzzz-no-match");
    expect(screen.getByRole("status")).toHaveTextContent("No matches");
  });
});

describe("contextual scopes", () => {
  function Pane() {
    const pane = useRef<HTMLDivElement>(null);
    const section = useRef<HTMLElement>(null);
    const entry = (
      scope: "chat" | "discussions",
      label: string
    ): PaletteItem => ({
      id: `${scope}-${label}`,
      scope,
      label,
      access: "palette-only",
      run: () => undefined,
    });
    usePaletteScope(pane, () => [
      contextScope("chat", [entry("chat", "Chat entry")]),
    ]);
    usePaletteScope(section, () => [
      contextScope("discussions", [entry("discussions", "Reply entry")]),
    ]);
    return (
      <div ref={pane}>
        <section ref={section}>
          <button type="button">Thread row</button>
        </section>
      </div>
    );
  }

  beforeEach(() => {
    useUIStore.getState().closePalette();
  });

  it.each(["", "new review", "branch", "diff"])(
    "offers New review once beside a focused area's own commands for '%s'",
    (query) => {
      render(
        <MemoryRouter>
          <CommandPalette />
          <Pane />
          <LocationProbe />
        </MemoryRouter>
      );
      act(() => { screen.getByRole("button", { name: "Thread row" }).focus(); });
      openPalette();
      type(query);
      expect(screen.getAllByRole("option").at(-1)).toHaveTextContent("New review");
      fireEvent.click(screen.getByRole("tab", { name: "All" }));
      expect(screen.getAllByRole("option", { name: "New review" })).toHaveLength(1);
      fireEvent.click(screen.getByRole("option", { name: "New review" }));
      expect(screen.getByTestId("location")).toHaveTextContent("/reviews/new");
    }
  );

  it("offers Set up dictation beside a focused area's own commands", () => {
    render(
      <MemoryRouter>
        <CommandPalette />
        <Pane />
      </MemoryRouter>
    );
    act(() => { screen.getByRole("button", { name: "Thread row" }).focus(); });
    openPalette();
    type("dictation");
    expect(screen.getByRole("option", { name: "Set up dictation" })).toBeVisible();
  });

  it.each([
    ["/reviews", 1], ["/reviews/r1", 1], ["/reviews/new", 0], ["/tasks", 0],
  ])("on %s offers Refresh %i times", (path, times) => {
    renderPalette(path);
    openPalette();
    type("refresh git");
    expect(screen.queryAllByRole("option", { name: /^Refresh/ })).toHaveLength(times);
  });

  it("⌘K opens on the focused section; Tab and ⇧Tab walk section, chat, Chats, app scopes", () => {
    render(
      <MemoryRouter>
        <CommandPalette />
        <Pane />
      </MemoryRouter>
    );
    act(() => screen.getByRole("button", { name: "Thread row" }).focus());
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    const input = screen.getByTestId("command-palette-input");
    const tabs = screen.getAllByRole("tab").map((tab) => tab.textContent);
    expect(tabs.slice(0, 4)).toEqual([
      expect.stringMatching(/^Discussions/),
      expect.stringMatching(/^This chat/),
      expect.stringMatching(/^Chats/),
      expect.stringMatching(/^All/),
    ]);
    const selected = () =>
      screen
        .getAllByRole("tab")
        .find((tab) => tab.getAttribute("aria-selected") === "true")
        ?.textContent;
    expect(selected()).toMatch(/^Discussions/);
    expect(
      screen.getByRole("option", { name: /Reply entry/ })
    ).toBeInTheDocument();

    fireEvent.keyDown(input, { key: "Tab" });
    expect(selected()).toMatch(/^This chat/);
    expect(
      screen.getByRole("option", { name: /Chat entry/ })
    ).toBeInTheDocument();
    fireEvent.keyDown(input, { key: "Tab" });
    expect(selected()).toMatch(/^Chats/);
    fireEvent.keyDown(input, { key: "Tab", shiftKey: true });
    fireEvent.keyDown(input, { key: "Tab", shiftKey: true });
    expect(selected()).toMatch(/^Discussions/);
  });
});

describe("Chats tree", () => {
  const TICKET = "df875b15-de5c-47b4-9d13-9e967b2487ea";

  beforeEach(() => {
    useUIStore.getState().closePalette();
    const summary = (
      id: string,
      title: string,
      ticketId: string | null,
      updatedAt: string
    ) => ({
      messages: [],
      status: "open" as const,
      harness: "claude" as const,
      backendSessionId: null,
      providerResumeId: null,
      id,
      label: "Chat",
      title,
      association: ticketId ? { ticketId } : null,
      hasUserMessage: true,
      updatedAt,
    });
    replaceSessions(
      {
        live: summary("live", "Live polish", TICKET, "2026-11-20T10:00:00Z"),
        old: summary("old", "Old polish", TICKET, "2026-11-10T10:00:00Z"),
        loose: summary("loose", "Loose notes", null, "2026-11-12T10:00:00Z"),
      },
      true
    );
    useChatStore.setState({
      sessions: {},
      paneLayout: {
        order: [{ id: "pane-live", sessionId: "live" }],
        activeId: "pane-live",
      } as never,
    });
  });

  function openTree() {
    renderPalette();
    return openChatsScope();
  }

  function openChatsScope() {
    fireEvent.keyDown(window, { key: "k", metaKey: true });
    fireEvent.click(screen.getByRole("tab", { name: "Chats" }));
    return screen.getByTestId("command-palette-input");
  }

  const row = (name: RegExp) => screen.getByRole("treeitem", { name });

  it("opens on the Chats scope as an ARIA tree, on the first open chat", () => {
    const input = openTree();
    expect(screen.getByRole("tab", { name: "Chats" })).toHaveAttribute(
      "aria-selected",
      "true"
    );
    expect(input).toHaveAttribute("aria-haspopup", "tree");
    expect(screen.getByRole("tree")).toBeInTheDocument();
    const live = row(/Live polish/);
    expect(input).toHaveAttribute("aria-activedescendant", live.id);
    expect(live).toHaveAttribute("aria-level", "4");
    expect(live).toHaveTextContent(`open · ${chatNumberHint(0, 1)}`);
    expect(row(/Workspace epic/)).toHaveAttribute("aria-expanded", "true");
    expect(row(/GUI clean-up pass/)).toHaveTextContent("df875b15");
    // History-only "No ticket" starts collapsed; "Unrelated chore" has no chat.
    expect(row(/No ticket/)).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("treeitem", { name: /Loose notes/ })).toBeNull();
    expect(
      screen.queryByRole("treeitem", { name: /Unrelated chore/ })
    ).toBeNull();
  });

  it("activates an open chat and opens a history chat as a new tab with ↵", () => {
    const sessionIds = () =>
      useChatStore
        .getState()
        .paneLayout.order.map((pane) =>
          "sessionId" in pane ? pane.sessionId : null
        );
    const input = openTree();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(sessionIds()).toEqual(["live"]);
    expect(useChatStore.getState().paneLayout.activeId).toBe("pane-live");

    const reopened = openChatsScope();
    fireEvent.keyDown(reopened, { key: "ArrowDown" });
    expect(reopened).toHaveAttribute(
      "aria-activedescendant",
      row(/Old polish/).id
    );
    fireEvent.keyDown(reopened, { key: "Enter" });
    expect(sessionIds()).toEqual(["live", "old"]);
    expect(useChatStore.getState().activeSessionId).toBe("old");
  });

  it("walks branches with ←/→ only while the query is empty", () => {
    const input = openTree();
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(input).toHaveAttribute("aria-activedescendant", row(/No ticket/).id);
    fireEvent.keyDown(input, { key: "ArrowRight" });
    expect(row(/No ticket/)).toHaveAttribute("aria-expanded", "true");
    expect(row(/Loose notes/)).toBeInTheDocument();
    fireEvent.keyDown(input, { key: "ArrowLeft" });
    expect(row(/No ticket/)).toHaveAttribute("aria-expanded", "false");

    type("polish");
    // With a query the arrows move the caret instead.
    expect(fireEvent.keyDown(input, { key: "ArrowLeft" })).toBe(true);
    expect(fireEvent.keyDown(input, { key: "ArrowRight" })).toBe(true);
  });

  it("reaches project rows with ↑ and folds them with ←", () => {
    const input = openTree();
    for (let i = 0; i < 3; i++) fireEvent.keyDown(input, { key: "ArrowUp" });
    const project = screen
      .getAllByRole("treeitem")
      .find((item) => item.getAttribute("aria-level") === "1")!;
    expect(input).toHaveAttribute("aria-activedescendant", project.id);
    expect(project).toHaveAttribute("aria-selected", "true");
    fireEvent.keyDown(input, { key: "ArrowLeft" });
    expect(project).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("treeitem", { name: /Live polish/ })).toBeNull();
  });

  it("scrolls the active row into view as ↑/↓ move", () => {
    const scrollIntoView = vi.fn();
    Element.prototype.scrollIntoView = scrollIntoView;
    try {
      const input = openTree();
      scrollIntoView.mockClear();
      fireEvent.keyDown(input, { key: "ArrowDown" });
      expect(scrollIntoView).toHaveBeenCalledWith({ block: "nearest" });
      expect(scrollIntoView.mock.contexts.at(-1)).toBe(row(/Old polish/));
    } finally {
      delete (Element.prototype as Partial<Element>).scrollIntoView;
    }
  });

  it("matches the whole path, tokens from different levels, ancestors expanded", () => {
    openTree();
    type("epic old");
    expect(row(/Old polish/)).toBeInTheDocument();
    expect(screen.queryByRole("treeitem", { name: /Live polish/ })).toBeNull();
    expect(row(/GUI clean-up pass/)).toHaveAttribute("aria-expanded", "true");
    // Rows whose own words carry every token are emphasised.
    type("old");
    expect(row(/Old polish/)).toHaveAttribute("data-matched", "true");
    expect(row(/GUI clean-up pass/)).not.toHaveAttribute("data-matched");

    type("notes");
    expect(row(/Loose notes/)).toBeInTheDocument();
    expect(row(/No ticket/)).toHaveAttribute("aria-expanded", "true");

    type("nothing here");
    expect(screen.getByRole("status")).toHaveTextContent("No matching chats");
  });
});

describe("palette helpers", () => {
  it("lists open and saved chats once, most recent first, with ticket context", () => {
    const entries = paletteChatEntries(
      [
        {
          id: "a",
          label: "A",
          updatedAt: "2026-11-01",
          hasUserMessage: true,
          association: { ticketId: "t-1", ticketTitle: "Stored title" },
        },
        { id: "b", label: "B", updatedAt: "2026-11-03", hasUserMessage: true },
        {
          id: "empty",
          label: "Empty",
          updatedAt: "2026-11-04",
          hasUserMessage: false,
        },
        { id: "a", label: "A", status: "open" },
        {
          id: "inline",
          label: "Inline",
          status: "open",
          hasUserMessage: true,
          discussion: {
            parentChatId: "a",
            reviewThreadId: "thread",
            worktreePath: "/checkout",
          },
        },
        {
          id: "unbound",
          label: "Transient",
          status: "open",
          discussion: {
            parentChatId: "main",
            reviewThreadId: "thread",
            worktreePath: null,
          },
        },
        {
          id: "c",
          label: "C",
          updatedAt: "2026-11-02",
          hasUserMessage: true,
          association: { ticketId: "t-2" },
        },
      ],
      new Map([["t-2", "Looked-up title"]])
    );
    expect(entries.map((entry) => entry.sessionId)).toEqual(["b", "c", "a"]);
    expect(entries[1]).toMatchObject({
      hint: "Looked-up title",
      detail: "t-2",
    });
    expect(entries[2]).toMatchObject({ hint: "Stored title", open: true });
    expect(entries[2].keywords).toContain("t-1");
  });

  it("recognises ⌘K and Ctrl+K but not shifted or alt variants", () => {
    const base = {
      metaKey: false,
      ctrlKey: false,
      shiftKey: false,
      altKey: false,
    };
    expect(isPaletteShortcut({ ...base, key: "k", metaKey: true })).toBe(true);
    expect(isPaletteShortcut({ ...base, key: "K", ctrlKey: true })).toBe(true);
    expect(
      isPaletteShortcut({ ...base, key: "k", metaKey: true, shiftKey: true })
    ).toBe(false);
    expect(isPaletteShortcut({ ...base, key: "k" })).toBe(false);
  });
});
