import { beforeEach, describe, expect, it, vi } from "vitest";
import { createMockTask, render, screen, testProjectScope, userEvent, waitFor, within } from "../../test/test-utils";
import type { Section } from "../../bindings";
import { RecordSpec } from "./RecordSpec";

const mocks = vi.hoisted(() => ({
  addSection: vi.fn(),
  editSection: vi.fn(),
  removeSection: vi.fn(),
  toggleSectionDone: vi.fn(),
  swapSections: vi.fn(),
}));

vi.mock("../../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../bindings")>();
  return { ...actual, commands: { ...actual.commands, ...mocks } };
});

const section = (type: Section["type"], content: string, order: number, done: boolean | null = null): Section => ({
  type,
  content,
  order,
  done,
  done_at: null,
});

function renderSpec(sections: Section[]) {
  const onSectionsChanged = vi.fn();
  const task = createMockTask({ id: "task-1", description: "Why it matters", sections });
  render(<RecordSpec task={task} scope={testProjectScope} onDescriptionChange={vi.fn()} onSectionsChanged={onSectionsChanged} />);
  return { onSectionsChanged };
}

describe("RecordSpec", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    for (const mock of Object.values(mocks)) mock.mockResolvedValue({ status: "ok", data: null });
  });

  it("adds a constraint from the trailing add row", async () => {
    mocks.addSection.mockResolvedValue({ status: "ok", data: section("constraint", "Stay pure", 1) });
    renderSpec([section("constraint", "Keep it small", 0)]);

    await userEvent.click(screen.getByText("Add constraint"));
    await userEvent.type(screen.getByRole("textbox", { name: "New constraint" }), "Stay pure{Enter}");

    await waitFor(() => {
      expect(mocks.addSection).toHaveBeenCalledWith(testProjectScope, "task-1", "constraint", "Stay pure");
    });
  });

  it("adds a section type that is not present yet from the Add section menu", async () => {
    mocks.addSection.mockResolvedValue({ status: "ok", data: section("goal", "Ship it", 0) });
    renderSpec([]);

    await userEvent.click(screen.getByRole("button", { name: "Add section, relation or artifact" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "Goal" }));
    await userEvent.type(screen.getByRole("textbox", { name: "Goal" }), "Ship it");
    await userEvent.keyboard("{Meta>}{Enter}{/Meta}");

    await waitFor(() => {
      expect(mocks.addSection).toHaveBeenCalledWith(testProjectScope, "task-1", "goal", "Ship it");
    });
  });

  it("removes an item with an undo that re-adds it", async () => {
    mocks.removeSection.mockResolvedValue({ status: "ok", data: section("anti_pattern", "Global state", 0) });
    mocks.addSection.mockResolvedValue({ status: "ok", data: section("anti_pattern", "Global state", 1) });
    const { onSectionsChanged } = renderSpec([section("anti_pattern", "Global state", 0)]);

    await userEvent.click(screen.getByRole("button", { name: "Remove anti-pattern" }));
    await waitFor(() => {
      expect(mocks.removeSection).toHaveBeenCalledWith(testProjectScope, "task-1", "anti_pattern", 0);
    });
    expect(onSectionsChanged).toHaveBeenCalled();

    await userEvent.click(within(await screen.findByRole("status")).getByRole("button", { name: "Undo" }));
    await waitFor(() => {
      expect(mocks.addSection).toHaveBeenCalledWith(testProjectScope, "task-1", "anti_pattern", "Global state");
    });
  });

  it("reorders by swapping with the neighbour and disables moves past the ends", async () => {
    const { onSectionsChanged } = renderSpec([section("failure_test", "First", 0), section("failure_test", "Second", 3)]);
    const [firstUp] = screen.getAllByRole("button", { name: "Move failure test up" });
    const [, lastDown] = screen.getAllByRole("button", { name: "Move failure test down" });

    expect(firstUp).toBeDisabled();
    expect(lastDown).toBeDisabled();

    await userEvent.click(screen.getAllByRole("button", { name: "Move failure test down" }).at(0) ?? document.body);
    await waitFor(() => {
      expect(mocks.swapSections).toHaveBeenCalledWith(testProjectScope, "task-1", "failure_test", [0, 3]);
    });
    expect(onSectionsChanged).toHaveBeenCalled();
  });

  it("toggles checklist items and testing criteria by their own type", async () => {
    mocks.toggleSectionDone.mockResolvedValue({ status: "ok", data: section("testing_criterion", "Loads", 0, true) });
    renderSpec([section("checklist_item", "Loads", 0), section("testing_criterion", "Loads", 0)]);

    expect(screen.getByText("0/1 met")).toBeInTheDocument();
    await userEvent.click(screen.getByRole("checkbox", { name: "Mark done: testing criterion “Loads”" }));

    await waitFor(() => {
      expect(mocks.toggleSectionDone).toHaveBeenCalledWith(testProjectScope, "task-1", "testing_criterion", 0);
    });
  });

  it("removes a single-value section when its text is cleared", async () => {
    mocks.removeSection.mockResolvedValue({ status: "ok", data: section("context", "Old", 0) });
    renderSpec([section("context", "Old", 0)]);

    await userEvent.click(screen.getByRole("button", { name: "Old" }));
    await userEvent.clear(screen.getByRole("textbox", { name: "Context" }));
    await userEvent.keyboard("{Meta>}{Enter}{/Meta}");

    await waitFor(() => {
      expect(mocks.removeSection).toHaveBeenCalledWith(testProjectScope, "task-1", "context", 0);
    });
  });
});
