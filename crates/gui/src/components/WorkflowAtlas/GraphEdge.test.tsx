import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { GraphEdge } from "./GraphEdge";

describe("GraphEdge", () => {
  it("renders step, handoff, loop, and live edges with state classes and markers", () => {
    const { container, rerender } = render(<svg><GraphEdge d="M0 0 L10 10" kind="step" state="" /></svg>);
    const path = container.querySelector("path");
    expect(path).toHaveAttribute("d", "M0 0 L10 10");
    expect(path).toHaveClass("gedge", "k-step");
    expect(path).toHaveAttribute("marker-end", "url(#ge-arrow)");

    rerender(<svg><GraphEdge d="M0 0 L10 10" kind="handoff" state="lit" back /></svg>);
    expect(container.querySelector("path")).toHaveClass("gedge", "k-handoff", "lit", "back");
    expect(container.querySelector("path")).toHaveAttribute("marker-end", "url(#ge-arrow-back)");

    rerender(<svg><GraphEdge d="M0 0 L10 10" kind="loop" state="dim" markerEnd={null} /></svg>);
    expect(container.querySelector("path")).toHaveClass("gedge", "k-loop", "dim");
    expect(container.querySelector("path")).not.toHaveAttribute("marker-end");
  });
});
