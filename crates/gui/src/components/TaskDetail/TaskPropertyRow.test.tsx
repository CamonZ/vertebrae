import { describe, expect, it, vi } from "vitest";
import { createMockTask, render, screen, userEvent, waitFor } from "../../test/test-utils";
import { TaskPropertyRow, type TaskPropertyValues } from "./TaskPropertyRow";

const epic = createMockTask({ id: "epic-1", title: "Side panels epic", level: "epic" });
const other = createMockTask({ id: "epic-2", title: "Release epic", level: "epic" });

function renderRow(values: Partial<TaskPropertyValues> = {}) {
  const handlers = {
    onLevel: vi.fn(),
    onPriority: vi.fn(),
    onParent: vi.fn(),
    onTags: vi.fn(),
    onOpenTask: vi.fn(),
  };
  render(
    <TaskPropertyRow
      values={{ level: "ticket", priority: null, parent: null, tags: [], ...values }}
      tasks={[epic, other]}
      selfId="self"
      {...handlers}
    />
  );
  return handlers;
}

describe("TaskPropertyRow", () => {
  it("reads unset properties as invitations and set ones as their values", () => {
    renderRow({ priority: "high", tags: ["ui", "backend"] });

    expect(screen.getByTestId("property-level")).toHaveTextContent("Ticket");
    expect(screen.getByTestId("property-priority")).toHaveTextContent("High");
    expect(screen.getByTestId("property-priority")).toHaveAttribute("title", "Change priority");
    expect(screen.getByTestId("property-parent")).toHaveAttribute("title", "Set parent");
    expect(screen.getByTestId("property-tags")).toHaveTextContent("ui, backend");
  });

  it("picks a priority from the menu with the current one checked", async () => {
    const { onPriority } = renderRow({ priority: "low" });

    await userEvent.click(screen.getByTestId("property-priority"));
    expect(screen.getByRole("menuitemcheckbox", { name: "Low" })).toHaveAttribute("aria-checked", "true");
    await userEvent.click(screen.getByRole("menuitemcheckbox", { name: "Critical" }));

    expect(onPriority).toHaveBeenCalledWith("critical");
  });

  it("sets an empty parent through search", async () => {
    const { onParent } = renderRow();

    await userEvent.click(screen.getByTestId("property-parent"));
    await userEvent.click(screen.getByRole("option", { name: /Release epic/ }));
    expect(onParent).toHaveBeenCalledWith("epic-2");
  });

  it("opens and removes a set parent", async () => {
    const { onParent, onOpenTask } = renderRow({ parent: { id: "epic-1", title: "Side panels epic", level: "epic" } });

    await userEvent.click(screen.getByTestId("property-parent"));
    await userEvent.click(screen.getByRole("menuitem", { name: "Open parent" }));
    expect(onOpenTask).toHaveBeenCalledWith("epic-1");

    await userEvent.click(screen.getByTestId("property-parent"));
    await userEvent.click(screen.getByRole("menuitem", { name: "Remove parent" }));
    expect(onParent).toHaveBeenCalledWith(null);
  });

  it("edits tags in place and saves them parsed", async () => {
    const { onTags } = renderRow({ tags: ["ui"] });

    await userEvent.click(screen.getByTestId("property-tags"));
    const field = screen.getByRole("textbox", { name: "Tags" });
    await userEvent.clear(field);
    await userEvent.type(field, "ui, backend ,ui,{Enter}");

    await waitFor(() => { expect(onTags).toHaveBeenCalledWith(["ui", "backend"]); });
    expect(screen.queryByRole("textbox", { name: "Tags" })).not.toBeInTheDocument();
  });

  it("shows why a change failed", async () => {
    const { onLevel } = renderRow();
    onLevel.mockRejectedValue(new Error("an epic cannot have a parent"));

    await userEvent.click(screen.getByTestId("property-level"));
    await userEvent.click(screen.getByRole("menuitemcheckbox", { name: "Epic" }));

    expect(await screen.findByRole("alert")).toHaveTextContent("an epic cannot have a parent");
  });
});
