import { beforeEach, describe, expect, it, vi } from "vitest";
import { createMockTask, render, screen, testProjectScope, userEvent, waitFor } from "../../test/test-utils";
import { TaskRelationsEditor, type RelationKind } from "./TaskRelationsEditor";

const mocks = vi.hoisted(() => ({
  addDependency: vi.fn(),
  removeDependency: vi.fn(),
}));

vi.mock("../../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../bindings")>();
  return { ...actual, commands: { ...actual.commands, ...mocks } };
});

const blocker = createMockTask({ id: "blocker-1", title: "Sacrum reorder mutation", level: "ticket" });
const follower = createMockTask({ id: "follower-1", title: "Artifact editing", level: "ticket" });

function renderEditor(overrides: Parameters<typeof createMockTask>[0] = {}, dependentIds: string[] = [], picking: RelationKind | null = null) {
  const onChanged = vi.fn();
  const onPickingChange = vi.fn();
  const task = createMockTask({ id: "task-1", title: "This ticket", level: "ticket", ...overrides });
  const view = render(
    <TaskRelationsEditor
      task={task}
      scope={testProjectScope}
      allTasks={[task, blocker, follower]}
      dependentIds={dependentIds}
      picking={picking}
      onPickingChange={onPickingChange}
      onChanged={onChanged}
    />
  );
  return { onChanged, onPickingChange, container: view.container };
}

describe("TaskRelationsEditor", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    for (const mock of Object.values(mocks)) mock.mockResolvedValue({ status: "ok", data: null });
  });

  it("renders nothing while the task has no relations and none is being added", () => {
    const { container } = renderEditor();

    expect(container).toBeEmptyDOMElement();
  });

  it("adds a blocker picked from search", async () => {
    const { onChanged, onPickingChange } = renderEditor({}, [], "blockedBy");

    await userEvent.type(screen.getByRole("combobox", { name: "Add blocker" }), "sacrum");
    await userEvent.keyboard("{Enter}");

    await waitFor(() => {
      expect(mocks.addDependency).toHaveBeenCalledWith(testProjectScope, "task-1", "blocker-1");
    });
    expect(onChanged).toHaveBeenCalled();
    expect(onPickingChange).toHaveBeenCalledWith(null);
  });

  it("removes a blocker and a blocked task in the right direction", async () => {
    renderEditor({ dependency_ids: ["blocker-1"] }, ["follower-1"]);

    await userEvent.click(screen.getByRole("button", { name: "Remove blocker: Sacrum reorder mutation" }));
    await userEvent.click(screen.getByRole("button", { name: "Remove blocked task: Artifact editing" }));

    await waitFor(() => {
      expect(mocks.removeDependency).toHaveBeenCalledWith(testProjectScope, "task-1", "blocker-1");
      expect(mocks.removeDependency).toHaveBeenCalledWith(testProjectScope, "follower-1", "task-1");
    });
  });

  it("offers only tasks that are not already related and closes the picker on Escape", async () => {
    const { onPickingChange } = renderEditor({ dependency_ids: ["blocker-1"] }, [], "blockedBy");

    const options = screen.getAllByRole("option").map((option) => option.textContent).join("\n");
    expect(options).not.toContain("Sacrum reorder mutation");
    expect(options).not.toContain("This ticket");

    await userEvent.keyboard("{Escape}");
    expect(onPickingChange).toHaveBeenCalledWith(null);
  });

  it("shows the command error", async () => {
    mocks.addDependency.mockResolvedValue({ status: "error", error: { message: "would create a cycle" } });
    renderEditor({}, [], "blockedBy");

    await userEvent.click(screen.getByRole("option", { name: /Sacrum reorder mutation/ }));

    expect(await screen.findByRole("alert")).toHaveTextContent("would create a cycle");
  });
});
