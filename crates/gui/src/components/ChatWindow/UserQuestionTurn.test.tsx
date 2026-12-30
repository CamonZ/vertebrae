import { required } from "../../test/required";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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

const otherChoice = (index: number) => required(screen.getAllByLabelText("Something else")[index]);
const ownAnswer = (index: number) => within(required(screen.getAllByRole("group")[index])).getByLabelText("Your own answer");

describe("UserQuestionTurn", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resolvePermissionRequest.mockResolvedValue({ status: "ok", data: null });
  });

  it("renders options, enforces single-select/free-text mutual exclusion, and submits ordered answers", async () => {
    const onResolved = vi.fn();
    render(<UserQuestionTurn agentName="Codex" message={message()} sessionAvailable onResolved={onResolved} />);
    expect(screen.getAllByRole("checkbox")).toHaveLength(3);
    expect(screen.getAllByRole("radio")).toHaveLength(3);
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();

    const staging = screen.getByLabelText(/Staging/);
    fireEvent.click(staging); expect(staging).toBeChecked();
    fireEvent.click(otherChoice(1));
    expect(staging).not.toBeChecked();
    fireEvent.change(ownAnswer(1), { target: { value: "Canary" } });
    fireEvent.click(screen.getByLabelText(/Production/));
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    fireEvent.click(otherChoice(1));
    expect(ownAnswer(1)).toHaveValue("Canary");

    fireEvent.click(screen.getByLabelText(/Frontend/));
    fireEvent.click(screen.getByLabelText(/Backend/));
    fireEvent.click(otherChoice(0));
    fireEvent.change(ownAnswer(0), { target: { value: "Docs" } });
    fireEvent.click(screen.getByRole("button", { name: "Send answers" }));

    await waitFor(() => { expect(resolvePermissionRequest).toHaveBeenCalledWith({
      request_id: "req-1", behavior: "allow", message: null,
      updated_input: { questions: message().originalQuestions, answers: { "Which layers?": "Backend, Frontend, Docs", "Deployment target?": "Canary" } },
    }); });
    expect(onResolved).toHaveBeenCalledWith("req-1", { "Which layers?": "Backend, Frontend, Docs", "Deployment target?": "Canary" });
  });

  it("handles fixed_choice and approval presentations including resolved/unavailable states", async () => {
    const user = userEvent.setup();
    const { rerender } = render(<UserQuestionTurn agentName="Codex" message={message({ presentation: "fixed_choice" })} sessionAvailable onResolved={vi.fn()} />);
    expect(screen.getByText("Codex needs your answer")).toBeVisible();
    expect(screen.queryByLabelText("Something else")).not.toBeInTheDocument();
    const submit = screen.getByRole("button", { name: "Send answers" });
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
    rerender(<UserQuestionTurn agentName="Codex" message={approval} sessionAvailable onResolved={vi.fn()} />);
    await user.click(screen.getByRole("radio", { name: "Reject" }));
    await user.click(screen.getByRole("button", { name: "Confirm choice" }));
    await waitFor(() => { expect(resolvePermissionRequest).toHaveBeenCalledWith({
      request_id: "req-1", behavior: "allow", message: null,
      updated_input: { questions: approval.originalQuestions, answers: { "Read fixture": "Reject" } },
    }); });

    rerender(<UserQuestionTurn agentName="Codex" message={{ ...approval, status: "resolved" }} sessionAvailable onResolved={vi.fn()} />);
    expect(screen.getByText("Choice sent")).toBeVisible();
    rerender(<UserQuestionTurn agentName="Codex" message={{ ...approval, status: "unavailable" }} sessionAvailable={false} onResolved={vi.fn()} />);
    expect(screen.getByText("This approval is no longer available.")).toBeVisible();
    expect(screen.queryByRole("button")).not.toBeInTheDocument();
  });

  it("sends from the keyboard only once every question is answered", async () => {
    const user = userEvent.setup();
    const [layers, target] = message().questions;
    const questions = [required(layers), { ...required(target), options: [] }];
    render(<UserQuestionTurn agentName="Codex" message={message({ questions })} sessionAvailable onResolved={vi.fn()} />);

    const written = screen.getByRole("textbox", { name: /Deployment target/ });
    await user.type(written, "Canary{Enter}");
    expect(screen.getByRole("status")).toHaveTextContent("1 of 2 answered");
    expect(resolvePermissionRequest).not.toHaveBeenCalled();

    await user.click(screen.getByRole("checkbox", { name: /Backend/ }));
    await user.type(written, "{Enter}");
    await waitFor(() => { expect(resolvePermissionRequest).toHaveBeenCalledTimes(1); });
  });

  it("shows each question with the answer that was sent, and keeps unsent words readable", async () => {
    const user = userEvent.setup();
    const props = { agentName: "Codex", sessionAvailable: true, onResolved: vi.fn() };
    const answers = { "Which layers?": "Backend", "Deployment target?": "Canary" };
    const { unmount } = render(<UserQuestionTurn {...props} message={message({ status: "resolved", answers })} />);
    expect(screen.getAllByRole("term").map((term) => term.textContent)).toEqual(Object.keys(answers));
    expect(screen.getAllByRole("definition").map((answer) => answer.textContent)).toEqual(Object.values(answers));
    unmount();

    const { rerender } = render(<UserQuestionTurn {...props} message={message()} />);
    await user.click(otherChoice(1));
    await waitFor(() => { expect(ownAnswer(1)).toHaveFocus(); });
    await user.keyboard("Canary");
    rerender(<UserQuestionTurn {...props} message={message({ status: "unavailable" })} />);
    expect(screen.getByRole("definition")).toHaveTextContent("Canary");
    expect(screen.getByRole("status")).toHaveTextContent("Not sent");
  });

  it("prevents duplicate submission, handles retryable vs unavailable errors, and denies malformed input", async () => {
    resolvePermissionRequest.mockReturnValueOnce(new Promise(() => {}));
    const { unmount } = render(<UserQuestionTurn agentName="Codex" message={message()} sessionAvailable onResolved={vi.fn()} />);
    fireEvent.click(screen.getByLabelText(/Backend/)); fireEvent.click(screen.getByLabelText(/Staging/));
    const submit = screen.getByRole("button", { name: "Send answers" });
    fireEvent.click(submit); fireEvent.click(submit);
    await waitFor(() => expect(screen.getByText("Sending…")).toBeDisabled());
    expect(resolvePermissionRequest).toHaveBeenCalledTimes(1);
    unmount();

    const onUnavailable = vi.fn();
    resolvePermissionRequest
      .mockResolvedValueOnce({ status: "error", error: { kind: "internal", message: "Bridge disconnected" } })
      .mockResolvedValueOnce({ status: "error", error: { kind: "unavailable", message: "Connection lost" } });
    const v2 = render(<UserQuestionTurn agentName="Codex" message={message()} sessionAvailable onResolved={vi.fn()} onUnavailable={onUnavailable} />);
    fireEvent.click(screen.getByLabelText(/Backend/)); fireEvent.click(screen.getByLabelText(/Staging/));
    fireEvent.click(screen.getByRole("button", { name: "Send answers" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("Not sent. Nothing was lost, so you can try again. Details: Bridge disconnected");
    expect(screen.getByLabelText(/Backend/)).toBeChecked();
    expect(screen.getByLabelText(/Staging/)).toBeChecked();
    fireEvent.click(screen.getByRole("button", { name: "Send answers" }));
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Connection lost");
    expect(alert).not.toHaveTextContent("try again");
    expect(onUnavailable).toHaveBeenCalledWith("req-1");
    v2.unmount();

    resolvePermissionRequest.mockResolvedValue({ status: "ok", data: null });
    render(<UserQuestionTurn agentName="Codex" message={message({ questions: [], inputError: "questions must not be empty" })} sessionAvailable onResolved={vi.fn()} />);
    expect(screen.queryByRole("textbox")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Return error to Codex" }));
    await waitFor(() => { expect(resolvePermissionRequest).toHaveBeenCalledWith({
      request_id: "req-1", behavior: "deny", message: "questions must not be empty", updated_input: null,
    }); });
  });
});
