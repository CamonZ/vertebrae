import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import {
  dialog,
  GAMMA,
  openWithShortcut,
  renderSwitcher,
  resetSwitcher,
} from "./projectSwitcherFixture";

const mocks = vi.hoisted(() => ({
  getProjects: vi.fn(),
  setCurrentProject: vi.fn(),
  initializeProject: vi.fn(),
  openDialog: vi.fn(),
  selectProjectScope: vi.fn(),
}));

vi.mock("../../bindings", () => ({ commands: mocks }));

vi.mock("@tauri-apps/plugin-dialog", () => ({ open: mocks.openDialog }));

vi.mock("@tauri-apps/api/path", () => ({
  homeDir: () => Promise.resolve("/Users/dev"),
}));

vi.mock("../../stores", () => ({
  selectProjectScope: mocks.selectProjectScope,
}));

describe("ProjectSwitcher: Add project in the footer", () => {
  beforeEach(() => {
    resetSwitcher(mocks);
  });

  it("initializes, selects and opens the picked folder, showing progress meanwhile", async () => {
    const user = userEvent.setup();
    mocks.openDialog.mockResolvedValue("/Users/dev/Code/gamma");
    let finishInitializing!: (value: unknown) => void;
    mocks.initializeProject.mockReturnValue(
      new Promise((resolve) => {
        finishInitializing = resolve;
      })
    );
    renderSwitcher();
    await openWithShortcut(user);

    await user.click(screen.getByRole("button", { name: /add project/i }));

    expect(mocks.openDialog).toHaveBeenCalledWith(
      expect.objectContaining({ directory: true, multiple: false })
    );
    expect(screen.getByTestId("project-switcher-add")).toHaveTextContent(
      "Adding project…"
    );
    expect(screen.getByTestId("project-switcher-add")).toBeDisabled();
    await user.keyboard("{Escape}");
    expect(dialog()).toBeInTheDocument();

    act(() => {
      finishInitializing(GAMMA);
    });

    await waitFor(() => {
      expect(dialog()).not.toBeInTheDocument();
    });
    expect(mocks.initializeProject).toHaveBeenCalledWith(
      "/Users/dev/Code/gamma",
      null
    );
    expect(mocks.setCurrentProject).toHaveBeenCalledWith("gamma");
    expect(mocks.selectProjectScope).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("location")).toHaveTextContent(/^\/tasks$/);
  });

  it("shows an initialization error with Retry, which completes the add", async () => {
    const user = userEvent.setup();
    mocks.openDialog.mockResolvedValue("/Users/dev/Code/gamma");
    mocks.initializeProject
      .mockResolvedValueOnce({
        status: "error",
        error: { message: "Sacrum is unavailable" },
      })
      .mockResolvedValueOnce(GAMMA);
    renderSwitcher();
    await openWithShortcut(user);

    await user.click(screen.getByRole("button", { name: /add project/i }));

    expect(
      await screen.findByTestId("project-switcher-add-error")
    ).toHaveTextContent("Sacrum is unavailable");
    expect(mocks.setCurrentProject).not.toHaveBeenCalled();

    await user.click(screen.getByRole("button", { name: "Retry" }));

    await waitFor(() => {
      expect(mocks.setCurrentProject).toHaveBeenCalledWith("gamma");
    });
    expect(mocks.initializeProject).toHaveBeenCalledTimes(2);
    expect(screen.getByTestId("location")).toHaveTextContent(/^\/tasks$/);
  });

  it("surfaces a selection failure without resetting project state", async () => {
    const user = userEvent.setup();
    mocks.openDialog.mockResolvedValue("/Users/dev/Code/gamma");
    mocks.setCurrentProject.mockResolvedValue({
      status: "error",
      error: { message: "Could not select gamma" },
    });
    renderSwitcher();
    await openWithShortcut(user);

    await user.click(screen.getByRole("button", { name: /add project/i }));

    expect(
      await screen.findByTestId("project-switcher-add-error")
    ).toHaveTextContent("Could not select gamma");
    expect(mocks.selectProjectScope).not.toHaveBeenCalled();
  });

  it("reports a failing folder picker without a Retry", async () => {
    const user = userEvent.setup();
    mocks.openDialog.mockRejectedValue(new Error("Picker unavailable"));
    renderSwitcher();
    await openWithShortcut(user);

    await user.click(screen.getByRole("button", { name: /add project/i }));

    expect(
      await screen.findByTestId("project-switcher-add-error")
    ).toHaveTextContent("Picker unavailable");
    expect(
      screen.queryByRole("button", { name: "Retry" })
    ).not.toBeInTheDocument();
    expect(mocks.initializeProject).not.toHaveBeenCalled();
  });
});
