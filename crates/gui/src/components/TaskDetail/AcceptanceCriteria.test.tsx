import { describe, it, expect, vi } from "vitest";
import { screen, fireEvent, waitFor } from "@testing-library/react";
import { render, testProjectScope } from "../../test/test-utils";
import { AcceptanceCriteria } from "./AcceptanceCriteria";
import type { Section } from "../../bindings";

const mockToggleChecklistItemDone = vi.fn().mockResolvedValue({
  status: "ok",
  data: {
    type: "testing_criterion",
    content: "Criterion",
    order: 0,
    done: true,
    done_at: null,
  },
});

const mockUpdateTaskSectionsInQueryCache = vi.fn();

vi.mock("../../bindings", () => ({
  commands: {
    toggleChecklistItemDone: (...args: unknown[]) =>
      mockToggleChecklistItemDone(...args) as Promise<unknown>,
  },
}));

vi.mock("../../query", async () => {
  const actual = await vi.importActual("../../query");
  return {
    ...actual,
    updateTaskSectionsInQueryCache: (...args: unknown[]) => {
      mockUpdateTaskSectionsInQueryCache(...args);
    },
  };
});

const makeCriterion = (
  content: string,
  overrides: Partial<Section> = {},
): Section => ({
  type: "testing_criterion",
  content,
  order: 0,
  done: false,
  done_at: null,
  ...overrides,
});

describe("AcceptanceCriteria", () => {
  it("shows empty message when no criteria", () => {
    render(
      <AcceptanceCriteria scope={testProjectScope} criteria={[]} taskId="task-1" />,
    );
    expect(screen.getByText("No test criteria defined")).toBeInTheDocument();
  });

  it("shows progress summary and sorts criteria by order", () => {
    const criteria = [
      makeCriterion("Third", { order: 2, done: true, done_at: "2024-01-02" }),
      makeCriterion("First", { order: 0, done: true, done_at: "2024-01-01" }),
      makeCriterion("Second", { order: 1, done: false }),
    ];

    render(
      <AcceptanceCriteria scope={testProjectScope} criteria={criteria} taskId="task-1" />,
    );

    expect(screen.getByText("2/3 met")).toBeInTheDocument();
    expect(screen.getByText("67%")).toBeInTheDocument();
    expect(
      screen.getAllByText(/First|Second|Third/).map((el) => el.textContent),
    ).toEqual(["First", "Second", "Third"]);
  });

  it("styles met, pending, and not-met criteria distinctly", () => {
    const criteria = [
      makeCriterion("Met one", { order: 0, done: true, done_at: "2024-01-01" }),
      makeCriterion("Pending one", { order: 1, done: false, done_at: null }),
      makeCriterion("Failed one", { order: 2, done: false, done_at: "2024-01-01" }),
    ];

    render(
      <AcceptanceCriteria scope={testProjectScope} criteria={criteria} taskId="task-1" />,
    );

    const met = screen.getByText("Met one");
    expect(met.className).toContain("line-through");
    expect(met.closest("div[class*='rounded-']")?.className).toContain("bg-transparent");

    const pending = screen.getByText("Pending one");
    expect(pending.className).not.toContain("line-through");

    const failed = screen.getByText("Failed one");
    expect(failed.className).not.toContain("line-through");
    expect(failed.closest("div[class*='rounded-']")?.className).toContain(
      "bg-[var(--color-err-wash)]",
    );
  });

  it("shows machine badge and refs only when criterion has refs", () => {
    const criteria = [
      makeCriterion("No refs", { order: 0 }),
      makeCriterion("Tested criterion", {
        order: 1,
        refs: [
          {
            path: "tests/integration/app_test.rs",
            line_start: 42,
            line_end: null,
            name: null,
            description: null,
          },
        ],
      }),
    ];

    render(
      <AcceptanceCriteria scope={testProjectScope} criteria={criteria} taskId="task-1" />,
    );

    expect(screen.queryByText("human")).not.toBeInTheDocument();
    expect(screen.getAllByText("machine")).toHaveLength(1);
    expect(screen.getByText("app_test.rs")).toBeInTheDocument();
    expect(screen.getByText("L42")).toBeInTheDocument();
  });

  it("calls toggleChecklistItemDone and updates cache on click", async () => {
    render(
      <AcceptanceCriteria
        scope={testProjectScope}
        criteria={[makeCriterion("Toggle me", { order: 2 })]}
        taskId="task-1"
      />,
    );

    fireEvent.click(screen.getByRole("button", { name: /mark criterion as met/i }));

    await waitFor(() => {
      expect(mockToggleChecklistItemDone).toHaveBeenCalledWith(
        testProjectScope,
        "task-1",
        2,
      );
    });
    expect(mockUpdateTaskSectionsInQueryCache).toHaveBeenCalledWith(
      "task-1",
      expect.objectContaining({ done: true }),
      "upsert",
      testProjectScope,
    );
  });
});
