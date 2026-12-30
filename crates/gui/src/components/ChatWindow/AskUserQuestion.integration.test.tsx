import { phaseOf } from "../../chat/chatSession";
import { required } from "../../test/required";
import { EMPTY_WORKSPACE } from "../../chat/chatWorkspace";
import { localServerRpcResult } from "../../localServerClient";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { routePermissionRequestEvent } from "../../hooks/useLocalChatEventRouter";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import { ChatMessages } from "./ChatMessages";

vi.mock("../../localServerClient", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../localServerClient")>()),
  localServerRpcResult: vi.fn(),
}));
Element.prototype.scrollIntoView = vi.fn();

function TestChat() {
  const session = required(useChatStore((s) => s.sessions.session));
  return <ChatMessages sessionId="session" messages={session.messages} assistantLabel="Claude" isEmpty={session.messages.length === 0} isActive={phaseOf(session).backend !== null} isWaiting activityLabel="Thinking…" streamingAssistant={null} />;
}

describe("AskUserQuestion frontend integration", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    const session: ChatSession = { id: "session", label: "Claude", messages: [], status: "open", harness: "claude", backendSessionId: "backend-1", providerResumeId: "conversation-1", lifecycle: "streaming" };
    useChatStore.setState({ sessions: { session }, activeSessionId: "session", paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null }, panelOpen: true });
  });

  it("routes the real event through store/card and generated command wrapper", async () => {
    const originalQuestions = [{ question: "Which layers?", header: "Scope", options: [{ label: "Backend", description: "Rust" }, { label: "Frontend", description: "React" }], multiSelect: true }];
    const questions = originalQuestions.map(({ multiSelect, ...q }) => ({ ...q, multi_select: multiSelect }));
    vi.mocked(localServerRpcResult).mockResolvedValue({ status: "ok", data: { behavior: "allow", updatedInput: { questions: originalQuestions, answers: { "Which layers?": "Backend, Frontend" } } } });

    expect(routePermissionRequestEvent({
      request_id: "request-1", session_id: "backend-1", tool_name: "AskUserQuestion", tool_use_id: "tool-1",
      input: { questions: originalQuestions }, message: "AskUserQuestion needs approval", questions, input_error: null,
    })).toBe(true);

    render(<TestChat />);
    expect(screen.getAllByText("Which layers?")).toHaveLength(1);
    expect(screen.queryByText("Thinking…")).not.toBeInTheDocument();
    fireEvent.click(screen.getByLabelText(/Frontend/));
    fireEvent.click(screen.getByLabelText(/Backend/));
    fireEvent.click(screen.getByRole("button", { name: "Send answer" }));

    await waitFor(() => {
      expect(localServerRpcResult).toHaveBeenCalledWith("resolve_permission_request", {
        request_id: "request-1",
        decision: { behavior: "allow", message: null, updatedInput: { questions: originalQuestions, answers: { "Which layers?": "Backend, Frontend" } } },
      });
    });
    expect(await screen.findByText("Answered")).toBeInTheDocument();
    expect(screen.getAllByText("Thinking…")).not.toHaveLength(0);
    expect(screen.getByRole("definition")).toHaveTextContent("Backend, Frontend");
    expect(required(useChatStore.getState().sessions.session).messages).toEqual([expect.objectContaining({ kind: "user_question", requestId: "request-1", status: "resolved", answers: { "Which layers?": "Backend, Frontend" } })]);
  });
});
