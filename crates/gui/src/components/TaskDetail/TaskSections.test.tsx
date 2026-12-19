import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { testProjectScope } from "../../test/test-utils";
import { TaskSections } from "./TaskSections";
import type { Section, SectionType } from "../../bindings";

const mockAddSection = vi.fn();
const mockEditSection = vi.fn();
const mockRemoveSection = vi.fn();
const mockToggleChecklistItemDone = vi.fn();
const mockUpdateTaskSectionsInQueryCache = vi.fn();

vi.mock("../../bindings", async () => {
  const actual = await vi.importActual("../../bindings");
  return {
    ...actual,
    commands: {
      addSection: (...args: unknown[]) => mockAddSection(...args) as Promise<unknown>,
      editSection: (...args: unknown[]) => mockEditSection(...args) as Promise<unknown>,
      removeSection: (...args: unknown[]) => mockRemoveSection(...args) as Promise<unknown>,
      toggleChecklistItemDone: (...args: unknown[]) =>
        mockToggleChecklistItemDone(...args) as Promise<unknown>,
    },
  };
});

vi.mock("../../query", async () => {
  const actual = await vi.importActual("../../query");
  return {
    ...actual,
    updateTaskSectionsInQueryCache: (...args: unknown[]) => {
      mockUpdateTaskSectionsInQueryCache(...args);
    },
  };
});

const makeSection = (
  type: SectionType,
  content: string,
  overrides: Partial<Section> = {},
): Section => ({
  type,
  content,
  order: 0,
  done: false,
  done_at: null,
  ...overrides,
});

describe("TaskSections", () => {
  const defaultProps = {
    scope: testProjectScope,
    sections: [] as Section[],
    taskId: "task-123",
  };

  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("renders empty state, grouped sections, count badges, and collapsible behavior", async () => {
    const { rerender } = render(<TaskSections {...defaultProps} />);
    expect(screen.getByText("No sections defined")).toBeInTheDocument();
    expect(screen.getByText("Add Section")).toBeInTheDocument();

    const sections = [
      makeSection("goal", "The goal", { order: 0 }),
      makeSection("checklist_item", "Done step", { order: 0, done: true }),
      makeSection("checklist_item", "Pending step", { order: 1, done: false }),
      makeSection("constraint", "Constraint 1", { order: 0 }),
    ];
    rerender(<TaskSections {...defaultProps} sections={sections} />);

    // Goal and checklist items open by default; constraints collapsed
    expect(screen.getByText("The goal")).toBeInTheDocument();
    expect(screen.getByTitle("Mark as not done").querySelector("svg")).toBeInTheDocument();
    expect(screen.getByTitle("Mark as done")).toHaveTextContent("2");
    expect(
      screen.getByText("Checklist Items").closest("button")?.querySelector(".font-mono"),
    ).toHaveTextContent("2");
    expect(screen.queryByText("Constraint 1")).not.toBeInTheDocument();

    await userEvent.click(screen.getByText("Constraints"));
    expect(screen.getByText("Constraint 1")).toBeInTheDocument();
    expect(document.querySelectorAll(".rounded-full.bg-fg-mute")).toHaveLength(2);
  });

  it("opens/cancels type selector and adds a new section", async () => {
    const created = makeSection("checklist_item", "New item", { order: 0 });
    mockAddSection.mockResolvedValue({ status: "ok", data: created });

    render(<TaskSections {...defaultProps} />);

    await userEvent.click(screen.getByText("Add Section"));
    expect(screen.getByText("Select type:")).toBeInTheDocument();
    await userEvent.click(screen.getByTitle("Cancel"));
    expect(screen.queryByText("Select type:")).not.toBeInTheDocument();

    await userEvent.click(screen.getByText("Add Section"));
    await userEvent.click(screen.getByText("Checklist"));

    const addInput = screen
      .getAllByRole("textbox")
      .find((el) => el.getAttribute("placeholder")?.includes("checklist items"));
    expect(addInput).toBeDefined();
    if (addInput) {
      await userEvent.type(addInput, "New item");
      await userEvent.click(screen.getByRole("button", { name: /save/i }));
    }

    await waitFor(() => {
      expect(mockAddSection).toHaveBeenCalledWith(
        testProjectScope,
        "task-123",
        "checklist_item",
        "New item",
      );
    });
    expect(mockUpdateTaskSectionsInQueryCache).toHaveBeenCalledWith(
      "task-123",
      created,
      "upsert",
      testProjectScope,
    );
  });

  it("toggles, edits, and deletes sections with cache updates", async () => {
    const step = makeSection("checklist_item", "Original", { order: 0 });
    const toggled = { ...step, done: true };
    const edited = { ...step, content: "Updated" };
    mockToggleChecklistItemDone.mockResolvedValue({ status: "ok", data: toggled });
    mockEditSection.mockResolvedValue({ status: "ok", data: edited });
    mockRemoveSection.mockResolvedValue({ status: "ok", data: step });

    render(<TaskSections {...defaultProps} sections={[step]} />);

    // Toggle done
    await userEvent.click(screen.getByTitle("Mark as done"));
    await waitFor(() => {
      expect(mockToggleChecklistItemDone).toHaveBeenCalledWith(testProjectScope, "task-123", 0);
      expect(mockUpdateTaskSectionsInQueryCache).toHaveBeenCalledWith(
        "task-123",
        toggled,
        "upsert",
        testProjectScope,
      );
    });

    // Edit
    await userEvent.click(screen.getByText("Original"));
    const input = screen.getByRole("textbox");
    await userEvent.clear(input);
    await userEvent.type(input, "Updated");
    await userEvent.click(screen.getByRole("button", { name: /save/i }));
    await waitFor(() => {
      expect(mockEditSection).toHaveBeenCalledWith(
        testProjectScope,
        "task-123",
        "checklist_item",
        0,
        "Updated",
      );
    });

    // Delete
    await userEvent.click(screen.getByText("Original"));
    await userEvent.click(screen.getByRole("button", { name: /delete/i }));
    await waitFor(() => {
      expect(mockRemoveSection).toHaveBeenCalledWith(
        testProjectScope,
        "task-123",
        "checklist_item",
        0,
      );
    });
  });
});
