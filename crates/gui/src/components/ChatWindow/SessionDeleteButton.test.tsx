import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { SessionDeleteButton } from "./SessionDeleteButton";

describe("SessionDeleteButton", () => {
  it("renders accessible label, title, icon, optional data-mini-delete, and fires onClick", () => {
    const onClick = vi.fn();
    const { container, rerender } = render(<SessionDeleteButton label="My Chat" onClick={onClick} />);
    const btn = screen.getByRole("button", { name: "Delete local chat My Chat" });
    expect(btn).toHaveAttribute("title", "Delete local chat My Chat");
    expect(btn).not.toHaveAttribute("data-mini-delete");
    expect(container.querySelector("svg")).toBeInTheDocument();
    fireEvent.click(btn);
    expect(onClick).toHaveBeenCalledTimes(1);

    rerender(<SessionDeleteButton label="My Chat" onClick={onClick} dataMiniDelete />);
    expect(btn).toHaveAttribute("data-mini-delete");
  });
});
