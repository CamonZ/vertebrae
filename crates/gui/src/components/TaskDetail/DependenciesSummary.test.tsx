import { describe, it, expect, vi } from "vitest";
import { screen, fireEvent } from "@testing-library/react";
import { render } from "../../test/test-utils";
import { DependenciesSummary } from "./DependenciesSummary";

describe("DependenciesSummary", () => {
  it("shows empty message when no dependencies", () => {
    render(<DependenciesSummary parentId={null} dependsOnIds={[]} dependentIds={[]} />);
    expect(screen.getByText("No dependencies")).toBeInTheDocument();
  });

  it("shows parent, blocked by, and blocking links and hides empty groups", () => {
    const { rerender } = render(
      <DependenciesSummary
        parentId="parent-task-id-full"
        dependsOnIds={[]}
        dependentIds={[]}
      />,
    );
    expect(screen.getByText("Parent")).toBeInTheDocument();
    expect(screen.getByText("parent-t")).toBeInTheDocument();
    expect(screen.queryByText("Blocked by")).not.toBeInTheDocument();
    expect(screen.queryByText("Blocking")).not.toBeInTheDocument();

    rerender(
      <DependenciesSummary
        parentId={null}
        dependsOnIds={["abc12345-full-uuid", "xyz98765-full-uuid"]}
        dependentIds={["dependent-1-uuid"]}
      />,
    );
    expect(screen.getByText("Blocked by")).toBeInTheDocument();
    expect(screen.getByText("abc12345")).toBeInTheDocument();
    expect(screen.getByText("xyz98765")).toBeInTheDocument();
    expect(screen.getByText("Blocking")).toBeInTheDocument();
    expect(screen.getByText("dependen")).toBeInTheDocument();
  });

  it("calls onTaskSelect when a task link is clicked", () => {
    const onSelect = vi.fn();
    render(
      <DependenciesSummary
        parentId="parent-123"
        dependsOnIds={["dep-1-full-uuid-here"]}
        dependentIds={[]}
        onTaskSelect={onSelect}
      />,
    );

    const first = screen.getAllByTestId("dependencies-summary-link").at(0);
    expect(first).toBeDefined();
    if (first) fireEvent.click(first);
    expect(onSelect).toHaveBeenCalledWith("parent-123");
  });
});
