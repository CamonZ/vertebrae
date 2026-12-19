import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ChatMessage } from "../../stores/chatStore";
import { chatMessagesToThread } from "../ChatWindow/chatMessagesToThread";
import { Thread, type ThreadModel } from ".";

afterEach(() => { vi.unstubAllGlobals(); });

const TS = "2026-06-22T12:00:00Z";

function renderAsChatThread(thread: ThreadModel): HTMLElement {
  const { container } = render(<Thread thread={thread} mode="bare" reveal="shallow" showHead={false} interactive />);
  const prose = container.querySelector<HTMLElement>(".evprose");
  expect(prose).toBeInTheDocument();
  if (!prose) throw new Error("expected .evprose");
  return prose;
}

describe("chat agent prose markdown rendering", () => {
  it("renders partial prose literally and completed prose as block markdown", () => {
    const md = "Plan:\n\n- First item\n- Second item\n\n```bash\nvtb ready\n```";
    const partial = renderAsChatThread(chatMessagesToThread([{ kind: "assistant", text: md, timestamp: TS, isPartial: true }], { collapsed: new Set() }));
    expect(partial.querySelector(".markdown-content")).not.toBeInTheDocument();
    expect(partial.textContent).toBe(md);
    expect(partial.querySelector(".ev-cursor")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Copy raw Markdown" })).toBeNull();

    const completed = renderAsChatThread(chatMessagesToThread([{ kind: "user", text: "q?", timestamp: TS }, { kind: "assistant", text: md, timestamp: TS, isPartial: false }], { collapsed: new Set() }));
    expect(within(within(completed).getByRole("list")).getAllByRole("listitem").map((i) => i.textContent)).toEqual(["First item", "Second item"]);
    expect(completed.querySelector(".markdown-content code")).toHaveTextContent("vtb ready");
    expect(completed.querySelector(".ev-cursor")).not.toBeInTheDocument();
  });

  it("copies raw Markdown for user/assistant messages and reports clipboard errors", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("navigator", { ...navigator, clipboard: { writeText } });
    const messages = [
      { kind: "user" as const, text: "**Show** report", timestamp: TS },
      { kind: "assistant" as const, text: "| A | B |\n| - | - |\n| 1 | 2 |", timestamp: TS, itemId: "first" },
    ];
    renderAsChatThread(chatMessagesToThread(messages satisfies ChatMessage[], { collapsed: new Set() }));
    expect(screen.getByRole("table")).toBeInTheDocument();
    const buttons = screen.getAllByRole("button", { name: "Copy raw Markdown" });
    expect(buttons).toHaveLength(2);
    for (const button of buttons) {
      act(() => { button.focus(); });
      fireEvent.click(button);
      await waitFor(() => { expect(button).toHaveAttribute("data-copy-status", "copied"); });
    }
    expect(writeText.mock.calls).toEqual(messages.map(({ text }) => [text]));

    writeText.mockRejectedValueOnce(new Error("denied"));
    if (buttons[0]) fireEvent.click(buttons[0]);
    expect(await screen.findByText("Could not copy")).toHaveRole("status");
  });
});
