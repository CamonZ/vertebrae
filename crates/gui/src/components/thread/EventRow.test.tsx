import { fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { useEffect } from "react";
import { describe, expect, it, vi } from "vitest";
import { ToolChanges, ToolRow } from "./EventRow";

function ExpensiveBody({ onMount }: { onMount: () => void }) {
  useEffect(onMount, [onMount]);
  return <span>expensive body</span>;
}

describe("ToolRow", () => {
  it("lazily mounts collapsed body on toggle and preserves local expansion across rerenders", async () => {
    const user = userEvent.setup();
    const onMount = vi.fn();
    const { container, rerender } = render(<ToolRow name="Read" status="done" collapsed body={<ExpensiveBody onMount={onMount} />} />);
    const header = screen.getByRole("button", { name: /Read/ });
    expect(onMount).not.toHaveBeenCalled();
    header.focus();
    await user.keyboard("{Enter}");
    expect(onMount).toHaveBeenCalledOnce();
    expect(container.querySelector(".evtool-bd")).toHaveAttribute("id", header.getAttribute("aria-controls"));

    rerender(<ToolRow name="Read" status="done" collapsed body="updated result" />);
    expect(screen.getByText("updated result")).toBeInTheDocument();
  });

  it("mounts controlled body only when owner toggles collapsed", () => {
    const onToggle = vi.fn();
    const onMount = vi.fn();
    const body = <ExpensiveBody onMount={onMount} />;
    const { rerender } = render(<ToolRow name="Read" status="done" collapsed onToggle={onToggle} body={body} />);
    fireEvent.click(screen.getByRole("button", { name: /Read/ }));
    expect(onToggle).toHaveBeenCalledOnce();
    expect(onMount).not.toHaveBeenCalled();
    rerender(<ToolRow name="Read" status="done" collapsed={false} onToggle={onToggle} body={body} />);
    expect(onMount).toHaveBeenCalledOnce();
    rerender(<ToolRow name="Read" status="done" collapsed onToggle={onToggle} body={body} />);
    expect(screen.queryByText("expensive body")).not.toBeInTheDocument();
  });

  it("renders large results/JSON in full, wraps shell commands, and skips generic row in ToolChanges", () => {
    const body = JSON.stringify({ rows: Array.from({ length: 200 }, (_, i) => ({ i })), tail: "TAIL-MARKER" });
    render(<ToolRow name="Query" status="done" body={body} />);
    expect(screen.getByText((t) => t.includes('"tail": "TAIL-MARKER"'))).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: /Show (full content|more|less)/ })).not.toBeInTheDocument();

    const cmd = `${"x".repeat(140)} --end`;
    const { container } = render(<ToolRow kind="shell" cmd={cmd} status="pending" />);
    expect(container.querySelector(".evtool")).toHaveClass("shell", "pending");
    expect(container.querySelector(".evtool-name")).toHaveTextContent(cmd);
    expect(container.querySelector(".evtool-prompt")).toHaveTextContent("$");

    const { container: tc } = render(<ToolChanges name="Bash" status="done" />);
    expect(tc.querySelector(".evtool")).not.toBeInTheDocument();
  });
});
