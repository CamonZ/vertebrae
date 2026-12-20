import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { InlineEditField } from "./InlineEditField";

function renderField(props: Partial<React.ComponentProps<typeof InlineEditField>> = {}) {
  const onSave = vi.fn().mockResolvedValue(undefined);
  const view = render(
    <div>
      <InlineEditField label="Field" value="Test value" onSave={onSave} {...props} />
      <button type="button">Elsewhere</button>
    </div>,
  );

  return { ...view, onSave: props.onSave ?? onSave };
}

describe("InlineEditField", () => {
  it("shows the value, or an action-worded placeholder, and edits in place on click or Enter", async () => {
    const { rerender } = render(<InlineEditField label="Tags" value="" onSave={vi.fn()} />);
    expect(screen.getByRole("button", { name: "Add tags" })).toBeInTheDocument();

    rerender(<InlineEditField label="Tags" value="alpha" onSave={vi.fn()} />);
    screen.getByRole("button", { name: "alpha" }).focus();
    await userEvent.keyboard("{Enter}");

    expect(screen.getByRole("textbox", { name: "Tags" })).toHaveValue("alpha");
    expect(screen.getByRole("textbox", { name: "Tags" })).toHaveFocus();
  });

  it("keeps a single-line field free of buttons: Enter saves, Escape reverts", async () => {
    const { onSave } = renderField();

    await userEvent.click(screen.getByText("Test value"));
    expect(screen.queryByRole("button", { name: /save|cancel/i })).not.toBeInTheDocument();

    await userEvent.clear(screen.getByRole("textbox"));
    await userEvent.type(screen.getByRole("textbox"), "Discard{Escape}");
    expect(screen.getByText("Test value")).toBeInTheDocument();

    await userEvent.click(screen.getByText("Test value"));
    await userEvent.clear(screen.getByRole("textbox"));
    await userEvent.type(screen.getByRole("textbox"), "New value{Enter}");
    await waitFor(() => { expect(onSave).toHaveBeenCalledWith("New value"); });
  });

  it("saves when focus leaves the field and abandons a blank draft without an error", async () => {
    const { onSave } = renderField({ allowEmpty: false });

    await userEvent.click(screen.getByText("Test value"));
    await userEvent.type(screen.getByRole("textbox"), " more");
    await userEvent.click(screen.getByRole("button", { name: "Elsewhere" }));
    await waitFor(() => { expect(onSave).toHaveBeenCalledWith("Test value more"); });

    await userEvent.click(screen.getByText("Test value"));
    await userEvent.clear(screen.getByRole("textbox"));
    await userEvent.click(screen.getByRole("button", { name: "Elsewhere" }));
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    expect(onSave).toHaveBeenCalledTimes(1);
  });

  it("gives multiline fields a footer with the shortcut, and saves on Command-Enter, not Enter", async () => {
    const onDelete = vi.fn();
    const { onSave } = renderField({ multiline: true, onDelete });

    await userEvent.click(screen.getByText("Test value"));
    const textarea = screen.getByRole("textbox");
    expect(textarea.tagName).toBe("TEXTAREA");
    expect(screen.getByText(/to save · Esc to cancel/)).toBeInTheDocument();

    await userEvent.type(textarea, "{Enter}Line 2");
    expect(onSave).not.toHaveBeenCalled();

    fireEvent.keyDown(textarea, { key: "Enter", metaKey: true });
    await waitFor(() => { expect(onSave).toHaveBeenCalledWith("Test value\nLine 2"); });

    await userEvent.click(screen.getByText(/Test value/));
    await userEvent.click(screen.getByRole("button", { name: "Remove" }));
    expect(onDelete).toHaveBeenCalled();
  });

  it("keeps editing with the error shown, marked invalid, when validation or saving fails", async () => {
    const onSave = vi.fn().mockRejectedValueOnce(new Error("Save failed"));
    renderField({ onSave, validate: (value) => (value === "bad" ? "Not allowed" : null) });

    await userEvent.click(screen.getByText("Test value"));
    await userEvent.clear(screen.getByRole("textbox"));
    await userEvent.type(screen.getByRole("textbox"), "bad{Enter}");
    expect(screen.getByRole("alert")).toHaveTextContent("Not allowed");
    expect(screen.getByRole("textbox")).toHaveAttribute("aria-invalid", "true");

    await userEvent.type(screen.getByRole("textbox"), "ly fine{Enter}");
    await waitFor(() => { expect(screen.getByRole("alert")).toHaveTextContent("Save failed"); });
    expect(screen.getByRole("textbox")).toHaveValue("badly fine");
  });

  it("keeps focus while saving and stays open to add the next item when clearing on save", async () => {
    let resolve = () => {};
    const onSave = vi.fn().mockImplementation(() => new Promise<void>((done) => { resolve = done; }));
    renderField({ value: "", onSave, startInEditMode: true, clearOnSave: true });

    const input = screen.getByRole("textbox");
    await userEvent.type(input, "Added{Enter}");
    expect(input).toHaveAttribute("aria-busy", "true");
    expect(screen.getByLabelText("Saving")).toBeInTheDocument();

    resolve();
    await waitFor(() => { expect(input).toHaveValue(""); });
    expect(input).toHaveFocus();
  });
});
