import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { testProjectScope } from "../../test/test-utils";
import { TaskCodeRefs } from "./TaskCodeRefs";

const mockAddCodeRef = vi.fn().mockResolvedValue({ status: "ok", data: null });
const mockReplaceCodeRefs = vi.fn().mockResolvedValue({ status: "ok", data: null });
const mockRemoveCodeRefs = vi.fn().mockResolvedValue({ status: "ok", data: null });

vi.mock("../../bindings", () => ({
  commands: {
    addCodeRef: (...args: unknown[]) => mockAddCodeRef(...args) as Promise<unknown>,
    replaceCodeRefs: (...args: unknown[]) => mockReplaceCodeRefs(...args) as Promise<unknown>,
    removeCodeRefs: (...args: unknown[]) => mockRemoveCodeRefs(...args) as Promise<unknown>,
  },
}));

describe("TaskCodeRefs", () => {
  const defaultProps = {
    scope: testProjectScope,
    codeRefs: [],
    taskId: "task-123",
    onCodeRefsChanged: vi.fn(),
  };

  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("renders empty state and displays refs with names, descriptions, and line ranges", () => {
    const { rerender } = render(<TaskCodeRefs {...defaultProps} />);
    expect(screen.getByText("No code references")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: /add code reference/i })).toBeInTheDocument();

    rerender(
      <TaskCodeRefs
        {...defaultProps}
        codeRefs={[
          { path: "src/main.rs", line_start: 42, line_end: null, name: "main function", description: "Entry point" },
          { path: "src/lib.rs", line_start: 10, line_end: 20, name: null, description: null },
          { path: "README.md", line_start: null, line_end: null, name: null, description: null },
        ]}
      />,
    );

    expect(screen.getByText("src/main.rs")).toBeInTheDocument();
    expect(screen.getByText("main function")).toBeInTheDocument();
    expect(screen.getByText("Entry point")).toBeInTheDocument();
    expect(screen.getByText("L42")).toBeInTheDocument();
    expect(screen.getByText("L10-20")).toBeInTheDocument();
    expect(screen.getByText("README.md")).toBeInTheDocument();
  });

  it("adds code refs, parses line ranges, validates empty path, and cancels on Esc/Cancel", async () => {
    render(<TaskCodeRefs {...defaultProps} />);

    await userEvent.click(screen.getByRole("button", { name: /add code reference/i }));
    await userEvent.click(screen.getByRole("button", { name: /save/i }));
    expect(screen.getByText("Path is required")).toBeInTheDocument();

    await userEvent.keyboard("{Escape}");
    expect(screen.queryByPlaceholderText(/file path/i)).not.toBeInTheDocument();

    await userEvent.click(screen.getByRole("button", { name: /add code reference/i }));
    await userEvent.type(screen.getByPlaceholderText(/file path/i), "src/file.rs:L10-20");
    await userEvent.click(screen.getByRole("button", { name: /save/i }));

    await waitFor(() => {
      expect(mockAddCodeRef).toHaveBeenCalledWith(testProjectScope, "task-123", {
        path: "src/file.rs",
        line_start: 10,
        line_end: 20,
        name: null,
        description: null,
      });
    });
    expect(defaultProps.onCodeRefsChanged).toHaveBeenCalled();
  });

  it("saves add form on Ctrl+Enter and Cmd+Enter", async () => {
    render(<TaskCodeRefs {...defaultProps} />);

    for (const mod of [{ ctrlKey: true }, { metaKey: true }]) {
      await userEvent.click(screen.getByRole("button", { name: /add code reference/i }));
      const pathInput = screen.getByPlaceholderText(/file path/i);
      await userEvent.type(pathInput, "src/file.rs:L42");
      fireEvent.keyDown(pathInput, { key: "Enter", ...mod });
      await waitFor(() => {
        expect(mockAddCodeRef).toHaveBeenCalled();
      });
      mockAddCodeRef.mockClear();
    }
  });

  it("edits and deletes existing code refs", async () => {
    const codeRefs = [
      { path: "src/main.rs", line_start: 42, line_end: null, name: "main", description: "Entry point" },
    ];
    render(<TaskCodeRefs {...defaultProps} codeRefs={codeRefs} />);

    await userEvent.click(screen.getByText("src/main.rs"));
    expect(screen.getByDisplayValue("42")).toBeInTheDocument();
    expect(screen.getByDisplayValue("main")).toBeInTheDocument();

    const pathInput = screen.getByDisplayValue("src/main.rs");
    await userEvent.clear(pathInput);
    await userEvent.type(pathInput, "src/updated.rs");
    await userEvent.click(screen.getByRole("button", { name: /save/i }));

    await waitFor(() => {
      expect(mockReplaceCodeRefs).toHaveBeenCalledWith(testProjectScope, "task-123", [
        { path: "src/updated.rs", line_start: 42, line_end: null, name: "main", description: "Entry point" },
      ]);
    });

    await userEvent.click(screen.getByText("src/main.rs"));
    await userEvent.click(screen.getByRole("button", { name: /delete/i }));
    await waitFor(() => {
      expect(mockRemoveCodeRefs).toHaveBeenCalledWith(testProjectScope, "task-123", [0]);
    });
    expect(defaultProps.onCodeRefsChanged).toHaveBeenCalled();
  });

  it("copies full path to clipboard", async () => {
    const mockWriteText = vi.fn().mockResolvedValue(undefined);
    Object.assign(navigator, { clipboard: { writeText: mockWriteText } });

    render(
      <TaskCodeRefs
        {...defaultProps}
        codeRefs={[{ path: "src/main.rs", line_start: 42, line_end: null, name: null, description: null }]}
      />,
    );

    await userEvent.click(screen.getByRole("button", { name: /copy path/i }));
    expect(mockWriteText).toHaveBeenCalledWith("src/main.rs:L42");
  });
});
