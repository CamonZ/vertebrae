import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { Fact } from "../../../bindings";
import { type FactGroup } from "./semanticFacts";
import type { SemanticLabel } from "./semanticHunks";
import { SemanticLabelRow } from "./SemanticLabel";

const call = (subject: string): Fact => ({ kind: { type: "call" }, change: { kind: "added", subject } });
const lock: Fact = { kind: { type: "lock" }, change: { kind: "added", subject: "CACHE.lock" } };
const group = (facts: Fact[], whole = false, omitted = 0): FactGroup => ({ owner: { keyword: "fn", name: "diff" }, whole, facts, omitted });
const label = (facts: FactGroup[], test = false): SemanticLabel => ({
  side: "additions", lineNumber: 3, scope: [{ kind: "function", keyword: "fn", name: "diff", old_line: 1, new_line: 1 }],
  chips: [{ kind: "changed" }], facts, test,
});

describe("SemanticLabelRow", () => {
  it("hides source expressions behind a keyboard-accessible Facts disclosure", () => {
    const branch: Fact = { kind: { type: "branch" }, change: { kind: "added", subject: "language != Language::Rust" } };
    const { container } = render(<SemanticLabelRow label={label([group([branch])])} onJump={vi.fn()} />);
    expect(container).not.toHaveTextContent("language != Language::Rust");
    expect(container.querySelector("[title]")).toBeNull();
    const more = screen.getByRole("button", { name: "Facts" });
    fireEvent.click(more);
    const panel = screen.getByRole("region", { name: "Facts" });
    expect(panel).toHaveFocus();
    expect(within(panel).getAllByRole("listitem").map((i) => i.textContent)).toEqual(["+ if language != Language::Rust"]);
    fireEvent.keyDown(panel, { key: "Escape" });
    expect(screen.queryByRole("region", { name: "Facts" })).toBeNull();
    expect(more).toHaveFocus();
  });

  it("groups added declaration facts and notes omitted count", () => {
    render(<SemanticLabelRow label={label([group([call("a"), call("b"), call("c"), lock], true, 1)])} onJump={vi.fn()} />);
    fireEvent.click(screen.getByRole("button", { name: "Facts" }));
    const panel = screen.getByRole("region", { name: "Facts" });
    expect(within(panel).getByText("Concurrency")).toBeInTheDocument();
    expect(within(panel).getByText("Calls")).toBeInTheDocument();
    expect(within(panel).getByText("1 more not listed")).toBeInTheDocument();
  });

  it("tags test scopes, wires single-line related jumps, and omits empty rows", () => {
    const { container, rerender } = render(<SemanticLabelRow label={label([], true)} onJump={vi.fn()} />);
    expect(screen.queryByRole("button")).toBeNull();
    expect(container.querySelector(".semantic-scope")?.textContent).toBe("fn difftest");
    const jump = vi.fn(), location = { path: "other.rs", line: 2, side: "new" as const };
    rerender(<SemanticLabelRow label={{ ...label([group([call("retry"), lock])]), singleLine: true }} onJump={vi.fn()} related={[{ text: "Calls retry (added)", location }]} onRelatedJump={jump} />);
    fireEvent.click(screen.getByRole("button", { name: "Calls retry (added) ↗" }));
    expect(jump).toHaveBeenCalledWith(location);
    fireEvent.click(screen.getByRole("button", { name: "Facts" }));
    expect(within(screen.getByRole("region", { name: "Facts" })).getByText("+ calls retry")).toBeVisible();
    rerender(<SemanticLabelRow label={{ ...label([]), singleLine: true, scope: [], chips: [{ kind: "added", declaration: { keyword: "const", name: "LIMIT" } }] }} onJump={vi.fn()} />);
    expect(container).toBeEmptyDOMElement();
  });
});
