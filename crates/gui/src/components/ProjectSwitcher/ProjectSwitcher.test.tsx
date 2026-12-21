import { useUIStore } from "../../stores/uiStore";
import { setConversationScope } from "../../stores/projectSelection";
import { required } from "../../test/required";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  dialog,
  openWithShortcut,
  optionNames,
  renderSwitcher,
  resetSwitcher,
  SELECTED,
  trigger,
} from "./projectSwitcherFixture";

const mocks = vi.hoisted(() => ({
  getProjects: vi.fn(),
  setCurrentProject: vi.fn(),
  selectProjectScope: vi.fn(),
}));

vi.mock("../../bindings", () => ({ commands: mocks }));

vi.mock("@tauri-apps/api/path", () => ({
  homeDir: () => Promise.resolve("/Users/dev"),
}));

vi.mock("../../stores", () => ({
  selectProjectScope: mocks.selectProjectScope,
}));

describe("ProjectSwitcher", () => {
  beforeEach(() => {
    resetSwitcher(mocks);
  });

  it("teaches ⌘O on the title-bar trigger and opens the palette with focus in the filter", async () => {
    const user = userEvent.setup();
    renderSwitcher();

    expect(trigger()).toHaveTextContent("alpha");
    expect(trigger()).toHaveAttribute("aria-keyshortcuts", "Meta+O");

    const palette = await openWithShortcut(user);

    expect(
      screen.getByRole("combobox", { name: "Search projects" })
    ).toHaveFocus();
    expect(trigger()).toHaveAttribute("aria-expanded", "true");
    expect(palette.closest("[data-tauri-drag-region]")).toBeNull();
    expect(palette.closest(".pointer-events-none")).toBeNull();
  });

  it("opens with focus in the filter when another surface asks for it, as ⌘K's Switch project does", async () => {
    renderSwitcher();

    act(() => {
      useUIStore.getState().openSwitcher();
    });

    expect(
      await screen.findByRole("option", { name: /zeta/ })
    ).toBeInTheDocument();
    expect(
      screen.getByRole("combobox", { name: "Search projects" })
    ).toHaveFocus();
  });

  it("⌘O closes the command palette and toggles the switcher", async () => {
    const user = userEvent.setup();
    useUIStore.getState().openPalette();
    renderSwitcher();

    await openWithShortcut(user);
    expect(useUIStore.getState().overlay.kind).not.toBe("command_palette");

    await user.keyboard("{Meta>}o{/Meta}");
    expect(dialog()).not.toBeInTheDocument();
  });

  it("filters by name and folder, switches with Enter, and stays on the page without the old project's links", async () => {
    const user = userEvent.setup();
    renderSwitcher("/artifacts?artifactId=old-artifact");
    await openWithShortcut(user);

    await user.keyboard("elix");

    expect(optionNames()).toEqual(["elixir", "elixir-2", "elixir-3"]);
    expect(
      screen
        .getAllByRole("option")
        .map((option) => option.lastElementChild?.textContent)
    ).toEqual(["~/Code/elixir", "~/Code/elixir-2", "/opt/clients/elixir-3"]);

    await user.keyboard("{ArrowDown}{Enter}");

    await waitFor(() => {
      expect(dialog()).not.toBeInTheDocument();
      expect(screen.getByTestId("location")).toHaveTextContent(/^\/artifacts$/);
    });
    expect(mocks.setCurrentProject).toHaveBeenCalledWith("elixir-2");
    expect(mocks.selectProjectScope).toHaveBeenCalledWith(SELECTED.data);
  });

  it("matches a folder typed from home", async () => {
    const user = userEvent.setup();
    renderSwitcher();
    await openWithShortcut(user);

    await user.keyboard("/opt");

    expect(optionNames()).toEqual(["elixir-3"]);
  });

  it("lists the project chosen last at the top the next time it opens", async () => {
    const user = userEvent.setup();
    renderSwitcher();
    await openWithShortcut(user);

    expect(optionNames()).toEqual([
      "alpha",
      "elixir",
      "elixir-2",
      "elixir-3",
      "zeta",
    ]);
    await user.click(screen.getByRole("option", { name: /zeta/ }));
    await waitFor(() => {
      expect(dialog()).not.toBeInTheDocument();
    });

    await openWithShortcut(user);

    expect(optionNames()).toEqual([
      "zeta",
      "alpha",
      "elixir",
      "elixir-2",
      "elixir-3",
    ]);
  });

  it("marks the current project and opens on the next one, so ⌘O Enter goes back and forth", async () => {
    const user = userEvent.setup();
    renderSwitcher();
    await openWithShortcut(user);

    const current = screen.getByRole("option", { name: /alpha/ });
    expect(current).toHaveAttribute("aria-current", "true");
    expect(current).toHaveTextContent("(current project)");
    expect(screen.getByTestId("project-switcher-entry-elixir")).toHaveAttribute(
      "aria-selected",
      "true"
    );
  });

  it("closes without switching when the current project is chosen", async () => {
    const user = userEvent.setup();
    renderSwitcher();
    await openWithShortcut(user);

    await user.click(screen.getByRole("option", { name: /alpha/ }));

    expect(dialog()).not.toBeInTheDocument();
    expect(mocks.setCurrentProject).not.toHaveBeenCalled();
    expect(screen.getByTestId("location")).toHaveTextContent("/tasks");
  });

  it("keeps the palette open with the reason when a switch fails, and the next try succeeds", async () => {
    const user = userEvent.setup();
    mocks.setCurrentProject.mockRejectedValueOnce(
      new Error("Switch unavailable")
    );
    renderSwitcher();
    await openWithShortcut(user);

    await user.click(screen.getByRole("option", { name: /zeta/ }));

    expect(await screen.findByRole("alert")).toHaveTextContent(
      "Switch unavailable"
    );
    expect(mocks.selectProjectScope).not.toHaveBeenCalled();

    await user.click(screen.getByRole("option", { name: /zeta/ }));

    await waitFor(() => {
      expect(dialog()).not.toBeInTheDocument();
    });
    expect(mocks.setCurrentProject).toHaveBeenCalledTimes(2);
  });

  it("toggles from the trigger, and Esc closes and hands focus back", async () => {
    const user = userEvent.setup();
    renderSwitcher();

    await user.click(trigger());
    expect(
      await screen.findByRole("dialog", { name: "Switch project" })
    ).toBeInTheDocument();
    await user.click(trigger());
    expect(dialog()).not.toBeInTheDocument();

    await user.click(trigger());
    await screen.findByRole("option", { name: /zeta/ });
    await user.keyboard("{Escape}");

    expect(dialog()).not.toBeInTheDocument();
    expect(trigger()).toHaveFocus();
  });

  it("keeps Tab inside the palette, through the filter, the active project's details and Add project", async () => {
    const user = userEvent.setup();
    renderSwitcher();
    const palette = await openWithShortcut(user);

    await user.tab();
    expect(within(palette).getByRole("button", { name: "Details of elixir" })).toHaveFocus();
    await user.tab();
    expect(
      within(palette).getByRole("button", { name: /add project/i })
    ).toHaveFocus();
    await user.tab();
    expect(
      screen.getByRole("combobox", { name: "Search projects" })
    ).toHaveFocus();
  });

  it("shows All projects from the top entry, and choosing the last project again leaves it without a backend switch", async () => {
    const user = userEvent.setup();
    renderSwitcher();
    await openWithShortcut(user);

    const [first] = screen.getAllByRole("option");
    expect(first).toHaveTextContent("All projects");
    await user.click(required(first));

    expect(dialog()).not.toBeInTheDocument();
    expect(trigger()).toHaveTextContent("All projects");

    await openWithShortcut(user);
    expect(screen.getByTestId("project-switcher-all-projects")).toHaveAttribute("aria-current", "true");
    expect(screen.getByRole("option", { name: /alpha/ })).not.toHaveAttribute("aria-current");
    await user.click(screen.getByRole("option", { name: /alpha/ }));

    expect(trigger()).toHaveTextContent("alpha");
    expect(mocks.setCurrentProject).not.toHaveBeenCalled();
  });

  it("picks a project for a new chat without changing the scope on screen", async () => {
    const user = userEvent.setup();
    const choose = vi.fn();
    setConversationScope("all");
    renderSwitcher();

    act(() => { useUIStore.getState().openChatProjectPicker(choose); });
    await screen.findByRole("dialog", { name: "Choose a project for the new conversation" });
    await screen.findByRole("option", { name: /zeta/ });
    expect(screen.queryByTestId("project-switcher-all-projects")).not.toBeInTheDocument();

    await user.keyboard("zeta{Enter}");

    expect(choose).toHaveBeenCalledWith(expect.objectContaining({ slug: "zeta" }));
    expect(trigger()).toHaveTextContent("All projects");
    expect(mocks.setCurrentProject).not.toHaveBeenCalled();
  });
});
