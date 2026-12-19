import { describe, it, expect } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { ConversationLogViewer } from "./ConversationLogViewer";
import type { SessionLog } from "../../bindings";

let nextEventId = 0;

const createLog = (
  type: string,
  data: Record<string, unknown>,
  createdAt: string,
): SessionLog => {
  const eventId = `viewer-event-${String(nextEventId++)}`;
  return {
    id: `log-${eventId}`,
    step_execution_id: "exec-1",
    format: "harness",
    content: JSON.stringify({
      version: 1,
      event_id: eventId,
      stream_id: "viewer-stream",
      correlation: {
        session_id: "session-123",
        thread_id: "viewer-thread",
        turn_id: `turn-${eventId}`,
      },
      timestamp: createdAt,
      semantics: "snapshot",
      type,
      data,
    }),
    created_at: createdAt,
  };
};

const thinking = (text: string, ts = "2024-01-01T10:00:00Z") =>
  createLog("reasoning", { text }, ts);

const toolCall = (
  name: string,
  input: Record<string, unknown>,
  ts = "2024-01-01T10:00:00Z",
) => createLog("tool_call", { tool_call_id: `tool-${name}-${ts}`, name, input }, ts);

describe("ConversationLogViewer", () => {
  it("shows empty message for missing or invalid logs", () => {
    const { rerender } = render(<ConversationLogViewer logs={[]} />);
    expect(screen.getByText("No conversation data available")).toBeInTheDocument();

    rerender(
      <ConversationLogViewer
        logs={[
          {
            id: "invalid-log",
            step_execution_id: "exec-1",
            format: "harness",
            content: "not valid json",
            created_at: "2024-01-01T10:00:00Z",
          },
        ]}
      />,
    );
    expect(screen.getByText("No conversation data available")).toBeInTheDocument();
  });

  it("omits session start/end banners and renders full thinking text", () => {
    const longText = "A".repeat(500);
    render(
      <ConversationLogViewer
        logs={[
          createLog(
            "session_started",
            { model: "claude-3-opus", provider_resume_id: "sess-123" },
            "2024-01-01T10:00:00Z",
          ),
          thinking(longText, "2024-01-01T10:00:01Z"),
          createLog(
            "run_finished",
            {
              status: "completed",
              metrics: { duration_ms: 5000, turn_count: 10, total_cost_usd: 0.05 },
            },
            "2024-01-01T10:00:02Z",
          ),
        ]}
      />,
    );

    expect(screen.queryByText("Session Started")).toBeNull();
    expect(screen.queryByText("Session Complete")).toBeNull();
    expect(screen.queryByText("Show more")).toBeNull();
    expect(screen.getByText(longText)).toBeInTheDocument();
  });

  it("displays Bash/Read tool calls and expands tool input on click", () => {
    render(
      <ConversationLogViewer
        logs={[
          toolCall("Bash", { command: "ls -la", timeout: 5000 }, "2024-01-01T10:00:00Z"),
          toolCall("Read", { file_path: "/path/to/file.ts" }, "2024-01-01T10:00:01Z"),
        ]}
      />,
    );

    expect(screen.getByText("Bash")).toBeInTheDocument();
    expect(screen.getByText("ls -la")).toBeInTheDocument();
    expect(screen.getByText("Read")).toBeInTheDocument();
    expect(screen.getByText("file.ts")).toBeInTheDocument();

    const first = screen.getAllByRole("button", { expanded: false }).at(0);
    expect(first).toBeDefined();
    if (first) fireEvent.click(first);
    expect(screen.getByText(/"timeout"/)).toBeInTheDocument();
    expect(screen.getByText(/5000/)).toBeInTheDocument();
  });

  it("paginates events and loads more on click", () => {
    const logs = Array.from({ length: 60 }, (_, i) =>
      thinking(`Message ${String(i)}`, `2024-01-01T10:00:${String(i).padStart(2, "0")}Z`),
    );
    render(<ConversationLogViewer logs={logs} initialLimit={10} />);

    expect(screen.getByText("Message 0")).toBeInTheDocument();
    expect(screen.getByText("Message 9")).toBeInTheDocument();
    expect(screen.queryByText("Message 10")).not.toBeInTheDocument();
    expect(screen.getByText(/Show more.*50 remaining/)).toBeInTheDocument();

    fireEvent.click(screen.getByText(/Show more/));
    expect(screen.getByText("Message 10")).toBeInTheDocument();
  });
});
