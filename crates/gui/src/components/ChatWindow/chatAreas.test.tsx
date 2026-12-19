import { act, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { moveChatArea } from "./chatAreas";

const Panes = ({ side }: { side: boolean[] }) => (
  <div className="hc-chat-panes">
    {side.map((open, i) => (
      <div key={i} data-pane-id={`p${String(i)}`}>
        <div data-transcript-viewport tabIndex={0} aria-label={`transcript ${String(i)}`} />
        <textarea data-testid="local-chat-composer" aria-label={`chat ${String(i)}`} />
        {open && <section tabIndex={-1} aria-label={`Discussions ${String(i)}`} data-chat-area="discussions" />}
      </div>
    ))}
  </div>
);

describe("moveChatArea", () => {
  it("cycles between composer/transcript and side column, and returns false when side is closed", () => {
    const { rerender } = render(<Panes side={[true, true]} />);
    const chat0 = screen.getByRole("textbox", { name: "chat 0" });
    const side0 = screen.getByRole("region", { name: "Discussions 0" });
    act(() => { chat0.focus(); });
    act(() => void moveChatArea(document.activeElement, 1)); expect(side0).toHaveFocus();
    act(() => void moveChatArea(document.activeElement, 1)); expect(chat0).toHaveFocus();
    act(() => void moveChatArea(document.activeElement, -1)); expect(side0).toHaveFocus();
    act(() => void moveChatArea(document.activeElement, -1)); expect(chat0).toHaveFocus();

    act(() => { screen.getByLabelText("transcript 0").focus(); });
    act(() => void moveChatArea(document.activeElement, 1)); expect(side0).toHaveFocus();

    rerender(<Panes side={[false, true]} />);
    const closedChat = screen.getByRole("textbox", { name: "chat 0" });
    expect(moveChatArea(closedChat, 1)).toBe(false);
    expect(closedChat).not.toHaveFocus();
  });
});
