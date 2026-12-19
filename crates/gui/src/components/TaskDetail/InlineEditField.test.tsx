import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { InlineEditField } from "./InlineEditField";

describe("InlineEditField", () => {
  const defaultProps = {
    value: "Test value",
    onSave: vi.fn(),
  };

  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("renders value or placeholder and enters edit mode on click", async () => {
    const { rerender } = render(<InlineEditField {...defaultProps} value="" />);
    expect(screen.getByText("Click to edit")).toBeInTheDocument();

    rerender(<InlineEditField {...defaultProps} />);
    await userEvent.click(screen.getByText("Test value"));

    expect(screen.getByRole("textbox")).toHaveValue("Test value");
    expect(screen.getByRole("button", { name: /save/i })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /cancel/i })).toBeInTheDocument();
    expect(document.querySelector(".bg-warn")).toBeInTheDocument();
  });

  it("saves on check click or Enter, skips unchanged, and cancels on Cancel or Escape", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    render(<InlineEditField {...defaultProps} onSave={onSave} />);

    // Unchanged does not call onSave
    await userEvent.click(screen.getByText("Test value"));
    await userEvent.click(screen.getByRole("button", { name: /save/i }));
    expect(onSave).not.toHaveBeenCalled();

    // Cancel reverts
    await userEvent.click(screen.getByText("Test value"));
    await userEvent.clear(screen.getByRole("textbox"));
    await userEvent.type(screen.getByRole("textbox"), "Discard");
    await userEvent.click(screen.getByRole("button", { name: /cancel/i }));
    expect(screen.getByText("Test value")).toBeInTheDocument();

    // Escape cancels
    await userEvent.click(screen.getByText("Test value"));
    await userEvent.keyboard("{Escape}");
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();

    // Enter saves
    await userEvent.click(screen.getByText("Test value"));
    await userEvent.clear(screen.getByRole("textbox"));
    await userEvent.type(screen.getByRole("textbox"), "New value{Enter}");
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith("New value");
    });
  });

  it("supports multiline textarea with resize, monospace, and Ctrl+Enter save", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const { rerender } = render(
      <InlineEditField {...defaultProps} onSave={onSave} multiline rows={4} monospace />,
    );

    await userEvent.click(screen.getByText("Test value"));
    const textarea = screen.getByRole("textbox");
    expect(textarea.tagName).toBe("TEXTAREA");
    expect(textarea).toHaveAttribute("rows", "4");
    expect(textarea).toHaveClass("resize-y", "font-mono");

    await userEvent.clear(textarea);
    await userEvent.type(textarea, "Line 1{Enter}");
    expect(onSave).not.toHaveBeenCalled();

    fireEvent.keyDown(textarea, { key: "Enter", ctrlKey: true });
    await waitFor(() => {
      expect(onSave).toHaveBeenCalled();
    });

    rerender(<InlineEditField {...defaultProps} multiline resize="none" />);
    await userEvent.click(screen.getByText("Test value"));
    expect(screen.getByRole("textbox")).toHaveClass("resize-none");
  });

  it("validates empty and custom rules, clearing error on change", async () => {
    const validate = vi.fn().mockReturnValue("Invalid input");
    const { rerender } = render(<InlineEditField {...defaultProps} allowEmpty={false} />);

    await userEvent.click(screen.getByText("Test value"));
    await userEvent.clear(screen.getByRole("textbox"));
    await userEvent.click(screen.getByRole("button", { name: /save/i }));
    expect(screen.getByText("This field cannot be empty")).toBeInTheDocument();

    await userEvent.type(screen.getByRole("textbox"), "Ok");
    expect(screen.queryByText("This field cannot be empty")).not.toBeInTheDocument();

    rerender(<InlineEditField {...defaultProps} validate={validate} startInEditMode />);
    await userEvent.click(screen.getByRole("button", { name: /save/i }));
    expect(screen.getByText("Invalid input")).toBeInTheDocument();
  });

  it("shows error messages when onSave rejects", async () => {
    const onSave = vi
      .fn()
      .mockRejectedValueOnce(new Error("Save failed"))
      .mockRejectedValueOnce("Unknown error");
    render(<InlineEditField {...defaultProps} onSave={onSave} startInEditMode />);

    await userEvent.click(screen.getByRole("button", { name: /save/i }));
    await waitFor(() => {
      expect(screen.getByText("Save failed")).toBeInTheDocument();
    });

    await userEvent.click(screen.getByRole("button", { name: /save/i }));
    await waitFor(() => {
      expect(screen.getByText("Failed to save")).toBeInTheDocument();
    });
  });

  it("disables controls and shows spinner while submitting", async () => {
    const onSave = vi.fn().mockImplementation(() => new Promise(() => {}));
    render(<InlineEditField {...defaultProps} onSave={onSave} startInEditMode />);

    await userEvent.click(screen.getByRole("button", { name: /save/i }));
    await waitFor(() => {
      expect(screen.getByRole("textbox")).toBeDisabled();
      expect(screen.getByRole("button", { name: /save/i })).toBeDisabled();
      expect(screen.getByRole("button", { name: /cancel/i })).toBeDisabled();
      expect(document.querySelector(".animate-spin")).toBeInTheDocument();
    });
  });

  it("supports startInEditMode, onCancel, clearOnSave, compact, prefix, and onDelete", async () => {
    const onSave = vi.fn().mockResolvedValue(undefined);
    const onCancel = vi.fn();
    const onDelete = vi.fn();

    const { rerender } = render(
      <InlineEditField
        value=""
        onSave={onSave}
        onCancel={onCancel}
        onDelete={onDelete}
        startInEditMode
        clearOnSave
        compact
        prefix={<span data-testid="custom-prefix">Prefix</span>}
      />,
    );

    const input = screen.getByRole("textbox");
    expect(input).toHaveFocus();
    expect(input).toHaveClass("px-2", "py-1");
    expect(screen.getByTestId("custom-prefix")).toBeInTheDocument();

    await userEvent.type(input, "Added{Enter}");
    await waitFor(() => {
      expect(onSave).toHaveBeenCalledWith("Added");
      expect(input).toHaveValue("");
    });

    await userEvent.click(screen.getByRole("button", { name: /delete/i }));
    expect(onDelete).toHaveBeenCalled();

    input.focus();
    await userEvent.keyboard("{Escape}");
    expect(onCancel).toHaveBeenCalled();

    rerender(
      <InlineEditField
        {...defaultProps}
        onDelete={onDelete}
        isDeleting
      />,
    );
    await userEvent.click(screen.getByText("Test value"));
    expect(screen.getByRole("textbox")).toBeDisabled();
    expect(screen.getByRole("button", { name: /save/i })).toBeDisabled();
    expect(screen.getByRole("button", { name: /delete/i }).querySelector(".animate-spin")).toBeInTheDocument();
  });
});
