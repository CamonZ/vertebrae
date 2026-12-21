import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import { ChatAssociation } from "./ChatAssociation";

describe("ChatAssociation", () => {
  it("keeps the entered ID after a failure, then closes and returns focus once linked", async () => {
    const user = userEvent.setup();
    const onCorrect = vi.fn().mockRejectedValueOnce(new Error("Unknown ticket")).mockResolvedValue(undefined);
    render(<ChatAssociation linked={false} diagnostic="Model offline" onCorrect={onCorrect} />);

    const trigger = screen.getByLabelText("Link an epic, ticket or task");
    await user.click(trigger);
    expect(screen.getByRole("status")).toHaveTextContent("Model offline");
    expect(screen.getByRole("button", { name: "Link" })).toBeDisabled();

    const input = screen.getByLabelText("Epic, ticket or task ID");
    await user.type(input, "deadbeef{Enter}");
    expect(await screen.findByRole("alert")).toHaveTextContent("Unknown ticket");
    expect(input).toHaveValue("deadbeef");

    await user.click(screen.getByRole("button", { name: "Link" }));
    expect(onCorrect).toHaveBeenLastCalledWith("deadbeef");
    expect(trigger.closest("details")).not.toHaveAttribute("open");
    expect(trigger).toHaveFocus();
  });

  it("unlinks explicitly and closes on Escape without changing anything", async () => {
    const user = userEvent.setup();
    const onCorrect = vi.fn().mockResolvedValue(undefined);
    render(<ChatAssociation linked diagnostic={null} onCorrect={onCorrect} />);

    const trigger = screen.getByLabelText("Change the linked epic, ticket or task");
    await user.click(trigger);
    await user.type(screen.getByLabelText("Epic, ticket or task ID"), "{Escape}");
    expect(trigger.closest("details")).not.toHaveAttribute("open");
    expect(onCorrect).not.toHaveBeenCalled();

    await user.click(trigger);
    await user.click(screen.getByRole("button", { name: "Unlink" }));
    expect(onCorrect).toHaveBeenCalledWith("");
  });
});
