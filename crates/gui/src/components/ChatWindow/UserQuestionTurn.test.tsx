import { required } from "../../test/required";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands as commandBindings } from "../../bindings";
import type { ChatMessage } from "../../stores/chatStore";
import { UserQuestionTurn } from "./UserQuestionTurn";

const commands = vi.mocked(commandBindings);
vi.mock("../../bindings", () => ({ commands: { resolvePermissionRequest: vi.fn() } }));
const resolvePermissionRequest = commands.resolvePermissionRequest;

function message(overrides: Partial<Extract<ChatMessage, { kind: "user_question" }>> = {}): Extract<ChatMessage, { kind: "user_question" }> {
  const questions = [
    { question: "Which layers?", header: "Scope", options: [{ label: "Backend", description: "Rust changes" }, { label: "Frontend", description: "React changes" }], multi_select: true },
    { question: "Deployment target?", header: "Deploy", options: [{ label: "Staging", description: "Test environment" }, { label: "Production", description: "Live environment" }], multi_select: false },
  ];
  return { kind: "user_question", requestId: "req-1", toolUseId: "tool-1", questions, originalQuestions: questions, status: "pending", timestamp: "2026-07-14T00:00:00Z", ...overrides };
}

describe("UserQuestionTurn", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resolvePermissionRequest.mockResolvedValue({ status: "ok", data: null });
  });

  it("renders options, enforces single-select/free-text mutual exclusion, and submits ordered answers", async () => {
    const onResolved = vi.fn();
    render(<UserQuestionTurn message={message()} sessionAvailable onResolved={onResolved} />);
    expect(screen.getAllByRole("checkbox")).toHaveLength(2);
    expect(screen.getAllByRole("radio")).toHaveLength(2);

    const other = screen.getAllByLabelText("Other answer (optional)");
    const staging = screen.getByLabelText(/Staging/);
    fireEvent.click(staging); expect(staging).toBeChecked();
    fireEvent.change(required(other[1]), { target: { value: "Canary" } });
    expect(staging).not.toBeChecked();
    fireEvent.click(screen.getByLabelText(/Production/)); expect(other[1]).toHaveValue("");

    fireEvent.click(screen.getByLabelText(/Frontend/));
    fireEvent.click(screen.getByLabelText(/Backend/));
    fireEvent.change(required(other[0]), { target: { value: "Docs" } });
    fireEvent.change(required(other[1]), { target: { value: "Canary" } });
    fireEvent.click(screen.getByRole("button", { name: "Submit answers" }));

    await waitFor(() => { expect(resolvePermissionRequest).toHaveBeenCalledWith({
      request_id: "req-1", behavior: "allow", message: null,
      updated_input: { questions: message().originalQuestions, answers: { "Which layers?": "Backend, Frontend, Docs", "Deployment target?": "Canary" } },
    }); });
    expect(onResolved).toHaveBeenCalledWith("req-1");
  });

  it("handles fixed_choice and approval presentations including resolved/unavailable states", async () => {
    const user = userEvent.setup();
    const { rerender } = render(<UserQuestionTurn message={message({ presentation: "fixed_choice" })} sessionAvailable onResolved={vi.fn()} />);
    expect(screen.getByText("Agent needs your input")).toBeVisible();
    expect(screen.queryByLabelText("Other answer (optional)")).not.toBeInTheDocument();
    const submit = screen.getByRole("button", { name: "Submit answers" });
    expect(submit).toBeDisabled();
    for (const g of screen.getAllByRole("group")) {
      const first = g.querySelector<HTMLInputElement>('input[type="radio"], input[type="checkbox"]');
      if (first) await user.click(first);
    }
    expect(submit).toBeEnabled();

    const approval = message({
      presentation: "approval",
      questions: [{ question: "Read fixture", header: "Agent permission", multi_select: false, options: [{ label: "Allow once", description: "" }, { label: "Reject", description: "" }] }],
    });
    rerender(<UserQuestionTurn message={approval} sessionAvailable onResolved={vi.fn()} />);
    await user.click(screen.getByRole("radio", { name: "Reject" }));
    await user.click(screen.getByRole("button", { name: "Confirm choice" }));
    await waitFor(() => { expect(resolvePermissionRequest).toHaveBeenCalledWith({
      request_id: "req-1", behavior: "allow", message: null,
      updated_input: { questions: approval.originalQuestions, answers: { "Read fixture": "Reject" } },
    }); });

    rerender(<UserQuestionTurn message={{ ...approval, status: "resolved" }} sessionAvailable onResolved={vi.fn()} />);
    expect(screen.getByText("Choice sent")).toBeVisible();
    rerender(<UserQuestionTurn message={{ ...approval, status: "unavailable" }} sessionAvailable={false} onResolved={vi.fn()} />);
    expect(screen.getByText("This approval is no longer available.")).toBeVisible();
    expect(screen.getByRole("button", { name: "Confirm choice" })).toBeDisabled();
  });

  it("prevents duplicate submission, handles retryable vs unavailable errors, and denies malformed input", async () => {
    resolvePermissionRequest.mockReturnValueOnce(new Promise(() => {}));
    const { unmount } = render(<UserQuestionTurn message={message()} sessionAvailable onResolved={vi.fn()} />);
    fireEvent.click(screen.getByLabelText(/Backend/)); fireEvent.click(screen.getByLabelText(/Staging/));
    const submit = screen.getByRole("button", { name: "Submit answers" });
    fireEvent.click(submit); fireEvent.click(submit);
    await waitFor(() => expect(screen.getByText("Submitting...")).toBeDisabled());
    expect(resolvePermissionRequest).toHaveBeenCalledTimes(1);
    unmount();

    const onUnavailable = vi.fn();
    resolvePermissionRequest
      .mockResolvedValueOnce({ status: "error", error: { kind: "internal", message: "Bridge disconnected" } })
      .mockResolvedValueOnce({ status: "error", error: { kind: "unavailable", message: "Connection lost" } });
    const v2 = render(<UserQuestionTurn message={message()} sessionAvailable onResolved={vi.fn()} onUnavailable={onUnavailable} />);
    fireEvent.click(screen.getByLabelText(/Backend/)); fireEvent.click(screen.getByLabelText(/Staging/));
    fireEvent.click(screen.getByRole("button", { name: "Submit answers" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Bridge disconnected You can retry.");
    fireEvent.click(screen.getByRole("button", { name: "Submit answers" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Connection lost");
    expect(alert).not.toHaveTextContent("You can retry");
    expect(onUnavailable).toHaveBeenCalledWith("req-1");
    v2.unmount();

    resolvePermissionRequest.mockResolvedValue({ status: "ok", data: null });
    render(<UserQuestionTurn message={message({ questions: [], inputError: "questions must not be empty" })} sessionAvailable onResolved={vi.fn()} />);
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Return error to Claude" }));
    await waitFor(() => { expect(resolvePermissionRequest).toHaveBeenCalledWith({
      request_id: "req-1", behavior: "deny", message: "questions must not be empty", updated_input: null,
    }); });
  });
});
