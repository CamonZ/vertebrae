import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { PermissionRequestTurn } from "./PermissionRequestTurn";
import { commands } from "../../bindings";
import type { ChatMessage } from "../../stores/chatStore";

vi.mock("../../bindings", () => ({ commands: { resolvePermissionRequest: vi.fn() } }));
const mockedCommands = vi.mocked(commands);

const msg = (overrides: Partial<Extract<ChatMessage, { kind: "permission_request" }>> = {}): Extract<ChatMessage, { kind: "permission_request" }> => ({
  kind: "permission_request", requestId: "req-1", toolName: "Write", message: "Write to /test/file.ts",
  input: '{"content": "hello"}', timestamp: "2024-01-01T12:00:00Z", ...overrides,
});

describe("PermissionRequestTurn", () => {
  beforeEach(() => vi.clearAllMocks());

  it("renders pending state, optional input textarea, and resolved fallback when requestId is absent", () => {
    const { rerender, unmount } = render(<PermissionRequestTurn message={msg()} />);
    expect(screen.getByText("Write")).toBeInTheDocument();
    expect(screen.getByText("Write to /test/file.ts")).toBeInTheDocument();
    expect(screen.getByText("Permission required")).toBeInTheDocument();
    expect(screen.queryByText(/resolved/)).not.toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
    const textarea = screen.getByRole("textbox");
    expect(textarea).toHaveValue('{"content": "hello"}');
    expect(textarea).toHaveAttribute("spellcheck", "false");

    rerender(<PermissionRequestTurn message={msg({ input: undefined })} />);
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    unmount();

    render(<PermissionRequestTurn message={msg({ requestId: undefined })} />);
    expect(screen.getByText(/Write resolved/)).toBeInTheDocument();
    expect(screen.queryByText("Approve")).not.toBeInTheDocument();
  });

  it.each([
    ["Approve", "allow", '{"content": "hello"}', null, { content: "hello" }, /Write approved/],
    ["Approve", "allow", "", null, {}, /Write approved/],
    ["Approve", "allow", "   ", null, {}, /Write approved/],
    ["Deny", "deny", '{"content": "hello"}', "Denied from Vertebrae GUI", null, /Write denied/],
  ] as const)("resolves with %s (%s) for input %j", async (btn, behavior, inputVal, message, updated_input, settledText) => {
    mockedCommands.resolvePermissionRequest.mockResolvedValue({ status: "ok", data: null });
    render(<PermissionRequestTurn message={msg()} />);
    if (inputVal !== '{"content": "hello"}') fireEvent.change(screen.getByRole("textbox"), { target: { value: inputVal } });
    fireEvent.click(screen.getByText(btn));

    await waitFor(() => { expect(mockedCommands.resolvePermissionRequest).toHaveBeenCalledWith({
      request_id: "req-1", behavior, message, updated_input,
    }); });
    await waitFor(() => expect(screen.getByText(settledText)).toBeInTheDocument());
    expect(screen.queryByText("Approve")).not.toBeInTheDocument();
    expect(screen.queryByText("Permission required")).not.toBeInTheDocument();
    if (behavior === "allow") expect(screen.getByText("Tool input")).toBeInTheDocument();
  });

  it.each([
    ["Approve", "Approving...", "Deny"],
    ["Deny", "Denying...", "Approve"],
  ])("disables both buttons and shows in-flight label while %s is pending", async (btn, busyLabel, otherBtn) => {
    mockedCommands.resolvePermissionRequest.mockReturnValue(new Promise(() => {}));
    render(<PermissionRequestTurn message={msg()} />);
    fireEvent.click(screen.getByText(btn));
    await waitFor(() => expect(screen.getByText(busyLabel)).toBeDisabled());
    expect(screen.getByText(otherBtn)).toBeDisabled();
  });

  it("validates JSON object input before submitting and handles internal vs not_found backend errors", async () => {
    render(<PermissionRequestTurn message={msg()} />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "{invalid json" } });
    fireEvent.click(screen.getByText("Approve"));
    await waitFor(() => expect(screen.getByRole("alert")).not.toBeEmptyDOMElement());

    fireEvent.change(screen.getByRole("textbox"), { target: { value: "[1, 2, 3]" } });
    fireEvent.click(screen.getByText("Approve"));
    await waitFor(() => expect(screen.getByText("Updated input must be a JSON object")).toBeInTheDocument());
    expect(mockedCommands.resolvePermissionRequest).not.toHaveBeenCalled();

    fireEvent.change(screen.getByRole("textbox"), { target: { value: "{}" } });
    mockedCommands.resolvePermissionRequest.mockResolvedValueOnce({ status: "error", error: { kind: "internal", message: "Backend rejected" } });
    fireEvent.click(screen.getByText("Approve"));
    await waitFor(() => expect(screen.getByText("Backend rejected")).toBeInTheDocument());

    mockedCommands.resolvePermissionRequest.mockResolvedValueOnce({ status: "error", error: { kind: "not_found", message: "Already resolved" } });
    fireEvent.click(screen.getByText("Approve"));
    await waitFor(() => expect(screen.getByText(/Write unavailable/)).toBeInTheDocument());
    expect(screen.queryByText("Approve")).not.toBeInTheDocument();
  });
});
