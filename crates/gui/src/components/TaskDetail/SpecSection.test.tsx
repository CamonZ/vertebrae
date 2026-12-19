import { describe, it, expect } from "vitest";
import { screen } from "@testing-library/react";
import { render } from "../../test/test-utils";
import { SpecSection } from "./SpecSection";
import type { Section } from "../../bindings";

const makeSection = (
  type: Section["type"],
  content: string,
  overrides: Partial<Section> = {},
): Section => ({
  type,
  content,
  order: 0,
  done: null,
  done_at: null,
  ...overrides,
});

describe("SpecSection", () => {
  it("shows description placeholder when empty and description when present", () => {
    const { rerender } = render(<SpecSection description={null} sections={[]} />);
    expect(screen.getByText("No description")).toBeInTheDocument();

    rerender(<SpecSection description="A detailed description" sections={[]} />);
    expect(screen.getByText("A detailed description")).toBeInTheDocument();
  });

  it("renders goals, spec subsections, and filters out testing_criterion", () => {
    const sections = [
      makeSection("goal", "First goal", { order: 0 }),
      makeSection("goal", "Second goal", { order: 1 }),
      makeSection("constraint", "Must be fast", { order: 0 }),
      makeSection("context", "Historical context"),
      makeSection("current_behavior", "Currently broken"),
      makeSection("desired_behavior", "Should work correctly"),
      makeSection("anti_pattern", "Do not bypass the service layer"),
      makeSection("failure_test", "Reject malformed task payloads"),
      makeSection("testing_criterion", "Should not appear in spec"),
    ];

    render(<SpecSection description="Supporting details" sections={sections} />);

    expect(screen.getByText("Goal")).toBeInTheDocument();
    expect(screen.getByText("First goal")).toBeInTheDocument();
    expect(screen.getByText("Second goal")).toBeInTheDocument();
    expect(screen.getByText("Supporting details")).toBeInTheDocument();
    expect(screen.getByText("Constraints")).toBeInTheDocument();
    expect(screen.getByText("Must be fast")).toBeInTheDocument();
    expect(screen.getByText("Context")).toBeInTheDocument();
    expect(screen.getByText("Historical context")).toBeInTheDocument();
    expect(screen.getByText("Current Behavior")).toBeInTheDocument();
    expect(screen.getByText("Currently broken")).toBeInTheDocument();
    expect(screen.getByText("Desired Behavior")).toBeInTheDocument();
    expect(screen.getByText("Should work correctly")).toBeInTheDocument();
    expect(screen.getByText("Anti Patterns")).toBeInTheDocument();
    expect(screen.getByText("Do not bypass the service layer")).toBeInTheDocument();
    expect(screen.getByText("Negative Tests")).toBeInTheDocument();
    expect(screen.getByText("Reject malformed task payloads")).toBeInTheDocument();
    expect(screen.queryByText("Should not appear in spec")).not.toBeInTheDocument();
  });

  it("shows checklist items with completion state", () => {
    const sections = [
      makeSection("checklist_item", "Complete first", { order: 0, done: true }),
      makeSection("checklist_item", "Complete second", { order: 1, done: false }),
    ];

    render(<SpecSection description={null} sections={sections} />);

    expect(screen.getByText("Checklist Items")).toBeInTheDocument();
    expect(screen.getByText("Complete first")).toHaveClass("line-through");
    expect(screen.getByText("Complete second")).not.toHaveClass("line-through");
  });
});
