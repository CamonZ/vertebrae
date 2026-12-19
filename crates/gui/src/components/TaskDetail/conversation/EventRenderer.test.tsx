import { describe, it, expect } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { useContext } from "react";
import {
  EventRenderer,
  TimeModeContext,
  formatDurationShort,
  formatTimeWithMs,
  formatDifferential,
  humanizeStepName,
} from "./EventRenderer";
import type {
  ConversationEvent,
  FileEditEvent,
  ThinkingEvent,
  ToolCallEvent,
  ToolResultEvent,
} from "../../../types/conversation";

describe("formatting helpers", () => {
  it("formats step names, durations, timestamps, and differentials", () => {
    expect(humanizeStepName("in_progress")).toBe("in progress");
    expect(humanizeStepName(null)).toBe("step");
    expect(humanizeStepName("")).toBe("step");

    expect(formatDurationShort(500)).toBe("500ms");
    expect(formatDurationShort(1500)).toBe("1.5s");
    expect(formatDurationShort(125000)).toBe("2m 5s");

    const out = formatTimeWithMs("2026-01-15T13:45:30.123Z");
    expect(out).toMatch(/^\d{2}:\d{2}:\d{2}\.\d{3}$/);
    expect(out.endsWith(".123")).toBe(true);

    const a = "2026-01-15T13:45:30.000Z";
    expect(formatDifferential(a, null)).toBe("—");
    expect(formatDifferential("2026-01-15T13:45:30.250Z", a)).toBe("250ms after");
    expect(formatDifferential("2026-01-15T13:45:32.500Z", a)).toBe("2.5s after");
    expect(formatDifferential("2026-01-15T13:47:35.000Z", a)).toBe("2m 5s after");
  });
});

describe("EventRenderer", () => {
  const ts = "2026-01-15T13:45:30.123Z";

  it("omits session_start, session_end, and unknown event kinds", () => {
    const events: ConversationEvent[] = [
      { kind: "session_start", timestamp: ts, model: "claude-opus-4-7", sessionId: "sess-1" },
      { kind: "session_end", timestamp: ts, durationMs: 1500, numTurns: 3, costUsd: 0.05 },
      { kind: "bogus" } as unknown as ConversationEvent,
    ];
    for (const event of events) {
      const { container } = render(<EventRenderer event={event} previousTimestamp={null} />);
      expect(container.firstChild).toBeNull();
    }
  });

  it("renders thinking text in full with level-tinted brain glyph", () => {
    const longText = "x".repeat(500);
    const event: ThinkingEvent = { kind: "thinking", timestamp: ts, text: longText };
    render(<EventRenderer event={event} previousTimestamp={null} level="epic" />);

    expect(screen.queryByText("Show more")).toBeNull();
    expect(screen.getByText(longText)).toBeInTheDocument();
    const glyph = screen.getByTestId("event-glyph");
    expect(glyph).toHaveAttribute("data-glyph", "brain");
    expect(glyph.className).toMatch(/text-info/);
  });

  it("renders tool_call as expandable ToolCallBlock", () => {
    const longArg = "x".repeat(500);
    const event: ToolCallEvent = {
      kind: "tool_call",
      timestamp: ts,
      toolId: "tool-1",
      toolName: "Bash",
      displayName: "Bash",
      icon: "terminal",
      summary: `ls -la ${longArg}`,
      input: { command: longArg },
    };
    render(<EventRenderer event={event} previousTimestamp={null} />);
    expect(screen.getByText("Bash")).toBeInTheDocument();
    expect(screen.getByText(`ls -la ${longArg}`)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { expanded: false }));
    expect(screen.getByText(/"command"/)).toBeInTheDocument();
  });

  it("renders tool_result in full and distinguishes errors", () => {
    const longResult = "y".repeat(500);
    const ok: ToolResultEvent = {
      kind: "tool_result",
      timestamp: ts,
      toolUseId: "t",
      isError: false,
      result: longResult,
    };
    const { rerender } = render(<EventRenderer event={ok} previousTimestamp={null} />);
    expect(screen.getByText(longResult)).toBeInTheDocument();
    expect(screen.getByTestId("event-glyph")).toHaveAttribute("data-variant", "filled");

    rerender(<EventRenderer event={{ ...ok, isError: true, result: "boom" }} previousTimestamp={null} />);
    expect(screen.getByText("boom").className).toMatch(/text-err/);
    expect(screen.getByTestId("event-glyph")).toHaveAttribute("data-variant", "error");
    expect(screen.getByTestId("event-glyph").className).toMatch(/text-err/);
  });

  it("renders assistant_message and todo_list blocks", () => {
    const { rerender } = render(
      <EventRenderer
        event={{ kind: "assistant_message", timestamp: ts, text: "Here is your final answer." }}
        previousTimestamp={null}
      />,
    );
    expect(screen.getByTestId("assistant-message")).toBeInTheDocument();
    expect(screen.getByText("assistant")).toBeInTheDocument();
    expect(screen.getByText("Here is your final answer.")).toBeInTheDocument();

    rerender(
      <EventRenderer
        event={{
          kind: "todo_list",
          timestamp: ts,
          itemId: "plan-1",
          items: [
            { text: "first step", completed: true },
            { text: "second step", completed: false },
          ],
        }}
        previousTimestamp={null}
      />,
    );
    expect(screen.getByTestId("todo-list")).toHaveAttribute("data-item-id", "plan-1");
    expect(screen.getByText("first step").className).toMatch(/line-through/);
    expect(screen.getByText("second step").className).not.toMatch(/line-through/);
  });

  it("renders file_edit statuses and toggles diff visibility on click", () => {
    const event: FileEditEvent = {
      kind: "file_edit",
      timestamp: ts,
      toolId: "fc1",
      status: "completed",
      changes: [
        { path: "src/foo.rs", kind: "update", diff: "@@ -1 +1 @@\n-old\n+new" },
        { path: "src/bar.rs", kind: "add" },
      ],
    };
    const { rerender } = render(<EventRenderer event={event} previousTimestamp={null} />);
    expect(screen.getByTestId("file-edit")).toHaveAttribute("data-status", "completed");
    expect(screen.queryByText("-old")).toBeNull();

    fireEvent.click(screen.getByText("src/foo.rs"));
    expect(screen.getByText("-old")).toBeInTheDocument();
    expect(screen.getByText("+new")).toBeInTheDocument();

    rerender(<EventRenderer event={{ ...event, status: "failed" }} previousTimestamp={null} />);
    expect(screen.getByText("patch failed").className).toMatch(/text-err/);

    rerender(<EventRenderer event={{ ...event, status: "started" }} previousTimestamp={null} />);
    expect(screen.getByText("patching")).toBeInTheDocument();
  });

  it("provides 'absolute' as default TimeModeContext", () => {
    function Reader() {
      return <span data-testid="mode">{useContext(TimeModeContext).mode}</span>;
    }
    render(<Reader />);
    expect(screen.getByTestId("mode").textContent).toBe("absolute");
  });
});
