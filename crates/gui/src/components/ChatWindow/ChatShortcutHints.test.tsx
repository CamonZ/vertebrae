import { required } from "../../test/required";
import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { ChatShortcutHints, CHAT_SHORTCUT_SECTIONS } from "./ChatShortcutHints";
import { CHANGES_HINT_GROUPS, TRANSCRIPT_HINTS } from "./chatShortcuts";

describe("ChatShortcutHints", () => {
  it("renders dialog, sections, transcript/deduped inline discussion bindings, and closes", () => {
    const onClose = vi.fn();
    const { container } = render(<ChatShortcutHints onClose={onClose} />);
    expect(screen.getByRole("dialog", { name: "Chat keyboard shortcuts" })).toBeInTheDocument();
    expect(container.querySelectorAll("kbd").length).toBeGreaterThan(0);

    for (const title of ["Chat shortcuts", "Panel", "Changes", "Previous file", "Chats", "Sessions", "Toggle chat", "Expand or collapse chat workspace", "Next chat needing you", "Send or queue during an active turn", "Steer the active turn from the composer"]) {
      expect(screen.getByText(title)).toBeInTheDocument();
    }
    expect(screen.queryByText(/Split/)).not.toBeInTheDocument();

    const transcript = screen.getByText("Transcript").closest("section");
    for (const { label } of TRANSCRIPT_HINTS) expect(transcript).toHaveTextContent(label);

    const inline = required(screen.getByRole("heading", { name: "Changes · inline discussion" }).closest("section"));
    const labels = [...inline.querySelectorAll("dd")].map((dd) => dd.textContent);
    const idx = CHANGES_HINT_GROUPS.findIndex(({ title }) => title === "Changes · inline discussion");
    const earlier = new Set(CHANGES_HINT_GROUPS.slice(0, idx).flatMap(({ hints }) => hints.map(({ keys, label }) => `${keys.join(" ")}:${label}`)));
    expect(labels).toEqual(required(CHANGES_HINT_GROUPS[idx]).hints.filter(({ keys, label }) => !earlier.has(`${keys.join(" ")}:${label}`)).map(({ label }) => label));
    expect(labels).not.toContain("Send to main chat");
    expect(screen.getByText("Send to main chat")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Close keyboard shortcuts" }));
    expect(onClose).toHaveBeenCalledTimes(1);

    expect(required(CHAT_SHORTCUT_SECTIONS[0]).title).toBe("Panes");
    for (const s of CHAT_SHORTCUT_SECTIONS) {
      expect(s.title).toBeTruthy();
      expect(s.shortcuts.length).toBeGreaterThan(0);
      for (const k of s.shortcuts) { expect(k.keys.length).toBeGreaterThan(0); expect(k.label).toBeTruthy(); }
    }
  });
});
