import { beforeEach, describe, expect, it, vi } from "vitest";
import { createMockTask, fireEvent, render, screen, testProjectScope, userEvent, waitFor } from "../../test/test-utils";
import { queryClient, queryKeys } from "../../query";
import { resetProjectScopedStores } from "../../stores/projectLifecycle";
import { getSelectedProjectScope } from "../../stores/projectSelection";
import { useUIStore } from "../../stores/uiStore";
import { SELECTED_PROJECT_TARGET } from "../../query/projectTarget";
import { TaskDraftPanel } from "./TaskDraftPanel";

const mocks = vi.hoisted(() => ({
  createTask: vi.fn(),
  updateTask: vi.fn(),
  listTasks: vi.fn(),
}));

vi.mock("../../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../bindings")>();
  return { ...actual, commands: { ...actual.commands, ...mocks } };
});

const epic = createMockTask({ id: "epic-1", title: "Side panels epic", level: "epic" });

function renderDraft(parentId: string | null = "epic-1") {
  const onClose = vi.fn();
  render(<TaskDraftPanel parentId={parentId} target={SELECTED_PROJECT_TARGET} onClose={onClose} />);
  return { onClose };
}

describe("TaskDraftPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetProjectScopedStores();
    queryClient.clear();
    mocks.listTasks.mockResolvedValue({ status: "ok", data: [epic] });
    queryClient.setQueryData(queryKeys.tasks.list(getSelectedProjectScope(), null), [epic]);
  });

  it("focuses the title and shows the prefilled parent", () => {
    renderDraft();

    expect(screen.getByRole("textbox", { name: "Title" })).toHaveFocus();
    expect(screen.getByText("Side panels epic")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /Create ticket/ })).toBeDisabled();
  });

  it("closes an untouched draft on Escape without creating anything", () => {
    const { onClose } = renderDraft();

    fireEvent.keyDown(window, { key: "Escape" });

    expect(onClose).toHaveBeenCalledTimes(1);
    expect(mocks.createTask).not.toHaveBeenCalled();
  });

  it("asks before discarding a touched draft", async () => {
    const { onClose } = renderDraft();

    await userEvent.type(screen.getByRole("textbox", { name: "Title" }), "Half a thought");
    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).not.toHaveBeenCalled();
    expect(screen.getByRole("status")).toHaveTextContent("Press Esc again to discard");

    fireEvent.keyDown(window, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
    expect(mocks.createTask).not.toHaveBeenCalled();
  });

  it("creates the record on ⌘↵ and opens it in the same panel slot", async () => {
    mocks.createTask.mockResolvedValue({ status: "ok", data: "new-ticket" });
    renderDraft();

    await userEvent.type(screen.getByRole("textbox", { name: "Title" }), "  Make panels editable ");
    await userEvent.type(screen.getByRole("textbox", { name: "Description" }), "Side panels only");
    await userEvent.keyboard("{Meta>}{Enter}{/Meta}");

    await waitFor(() => {
      expect(mocks.createTask).toHaveBeenCalledWith(testProjectScope, "Make panels editable", "Side panels only", "ticket", "epic-1");
    });
    await waitFor(() => {
      expect(useUIStore.getState().project.selection).toMatchObject({ type: "task", taskId: "new-ticket" });
    });
  });

  it("points at the missing title when ⌘↵ is pressed without one", async () => {
    renderDraft();
    const title = screen.getByRole("textbox", { name: "Title" });

    await userEvent.type(screen.getByRole("textbox", { name: "Description" }), "Body first");
    await userEvent.keyboard("{Meta>}{Enter}{/Meta}");

    expect(mocks.createTask).not.toHaveBeenCalled();
    expect(screen.getByRole("alert")).toHaveTextContent("Add a title to create the ticket");
    expect(title).toHaveFocus();
    expect(title).toHaveAttribute("aria-invalid", "true");

    await userEvent.type(title, "Now titled");
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(title).toHaveAttribute("aria-invalid", "false");
  });

  it("applies the chosen priority and tags right after creating the record", async () => {
    mocks.createTask.mockResolvedValue({ status: "ok", data: "new-ticket" });
    mocks.updateTask.mockResolvedValue({ status: "ok", data: null });
    renderDraft();

    await userEvent.type(screen.getByRole("textbox", { name: "Title" }), "Prioritised");
    await userEvent.click(screen.getByTestId("property-priority"));
    await userEvent.click(screen.getByRole("menuitemcheckbox", { name: "High" }));
    await userEvent.click(screen.getByTestId("property-tags"));
    await userEvent.type(screen.getByRole("textbox", { name: "Tags" }), "ui, gui{Enter}");
    await userEvent.click(screen.getByRole("button", { name: /Create ticket/ }));

    await waitFor(() => {
      expect(mocks.updateTask).toHaveBeenCalledWith(testProjectScope, "new-ticket", expect.objectContaining({ priority: "high", add_tags: ["ui", "gui"] }));
    });
  });

  it("keeps the draft and shows the error when creation fails", async () => {
    mocks.createTask.mockResolvedValue({ status: "error", error: { message: "Sacrum is offline" } });
    renderDraft(null);

    await userEvent.type(screen.getByRole("textbox", { name: "Title" }), "Offline ticket{Enter}");

    expect(await screen.findByRole("alert")).toHaveTextContent("Sacrum is offline");
    expect(screen.getByRole("textbox", { name: "Title" })).toHaveValue("Offline ticket");
  });
});
