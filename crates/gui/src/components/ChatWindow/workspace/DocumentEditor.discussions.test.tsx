import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { FileProps } from "@pierre/diffs/react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { expect, it, vi } from "vitest";
import { commands, type ReviewThread } from "../../../bindings";
import type { ReviewAnnotation } from "../../thread/toolChange/DiffCommentThread";
import { placeDiscussions, readSavedDiscussion } from "../restoreSelectionDiscussions";
import { SelectionDiscussionContext } from "../selectionDiscussionState";
import { EMPTY_DISCUSSION_DRAFT, discussionFirstTurn, type CodeSelection, type SelectionThread } from "../selectionDiscussions";
import DocumentEditor from "./DocumentEditor";

vi.mock("@pierre/diffs/react", async (orig) => ({
  ...(await orig<typeof import("@pierre/diffs/react")>()),
  File: function PierreFile({ file, options, lineAnnotations, renderAnnotation }: FileProps<ReviewAnnotation, undefined>) {
    const button = useRef<HTMLButtonElement>(null);
    // Like Pierre, lose the scroll position when given another annotation array.
    useLayoutEffect(() => {
      const scroller = button.current?.parentElement;
      if (scroller) scroller.scrollTop = 0;
    }, [lineAnnotations]);
    return (
      <>
        <button ref={button} type="button" onClick={() => options?.onGutterUtilityClick?.({ start: 2, end: 1 })}>Discuss lines 1–2</button>
        {lineAnnotations?.map((a) => <div key={a.lineNumber} aria-label={`Line ${String(a.lineNumber)}`}>{renderAnnotation?.(a, file)}</div>)}
      </>
    );
  },
}));
const checkout = "/fixture";

function FileFixture({ dirty = false, row, discuss = vi.fn() }: {
  dirty?: boolean; row?: ReviewThread;
  discuss?: NonNullable<React.ContextType<typeof SelectionDiscussionContext>>["discuss"];
}) {
  const [threads, setThreads] = useState<SelectionThread[]>([]);
  useEffect(() => {
    if (row) void readSavedDiscussion(row, { worktreePath: checkout, parentChatId: "chat" }, [], new Map()).then((r) => { if (r) setThreads(placeDiscussions([r])); });
  }, [row]);
  const ctx: NonNullable<React.ContextType<typeof SelectionDiscussionContext>> = {
    canAsk: true, canAskFullFile: true, threads, activeId: null, selection: null, select: vi.fn(), discuss,
    reopen: vi.fn(), send: vi.fn(), attach: vi.fn(), cancel: vi.fn(), deleteDiscussion: vi.fn(() => Promise.resolve()),
    toggleCollapsed: vi.fn(), focusTaken: vi.fn(),
    attachThread: vi.fn(), draft: vi.fn(() => EMPTY_DISCUSSION_DRAFT),
    setDraft: vi.fn(), subscribeDrafts: () => () => {}, link: vi.fn(() => Promise.resolve()), unlink: vi.fn(() => Promise.resolve()),
    focusRequest: null, collapsed: new Set(), anchorError: null,
  };
  return <SelectionDiscussionContext.Provider value={ctx}><DocumentEditor path="a.txt" contents={"saved first\nsaved second\nthird"} onChange={() => {}} dirty={dirty} discussionSource={{ checkout }} /></SelectionDiscussionContext.Provider>;
}

it("discusses a full-file range in file coordinates and blocks unsaved text", async () => {
  const user = userEvent.setup(), discuss = vi.fn().mockResolvedValue(true);
  const { rerender } = render(<FileFixture dirty discuss={discuss} />);
  await user.click(screen.getByRole("button", { name: "Discuss lines 1–2" }));
  expect(screen.getByRole("alert")).toHaveTextContent("Save your edits");
  expect(screen.queryByRole("textbox")).toBeNull(); expect(discuss).not.toHaveBeenCalled();
  rerender(<FileFixture discuss={discuss} />);
  await user.type(screen.getByRole("textbox", { name: "New selection discussion" }), "why?");
  await user.click(screen.getByRole("button", { name: "Discuss inline" }));
  expect(discuss).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ startLine: 1, endLine: 2, code: "saved first\nsaved second", fullFile: { checkout } }), "why?");
});

it("keeps the scroll position while annotations come and go", async () => {
  const user = userEvent.setup();
  const { rerender } = render(<FileFixture />);
  const open = screen.getByRole("button", { name: "Discuss lines 1–2" });
  const scroller = open.parentElement as HTMLElement;
  fireEvent.scroll(scroller, { target: { scrollTop: 120 } });

  await user.click(open);
  await user.type(screen.getByRole("textbox", { name: "New selection discussion" }), "why?");
  rerender(<FileFixture />);
  expect(scroller.scrollTop).toBe(120);

  await user.clear(screen.getByRole("textbox"));
  await user.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("textbox")).toBeNull();
  expect(scroller.scrollTop).toBe(120);
});

it("shows a restored discussion at its lines", async () => {
  const row: ReviewThread = { threadId: "saved-thread", revision: 1, checkoutPath: checkout, payload: { parentChatId: "chat", path: "a.txt", side: "RIGHT", homeKind: "worktree", toolUseId: null, originalCommitId: "commit", originalBlobId: "blob", originalStartLine: 1, originalLine: 1, startLine: 1, line: 1, status: "open", outdatedNoted: false, originKind: "local", originRef: "full-file:null" } };
  const read = vi.spyOn(commands, "readReviewAnchor").mockResolvedValue({ status: "ok", data: "saved first\n" });
  render(<FileFixture row={row} />);
  const reopen = await screen.findByRole("button", { name: "Reopen selection discussion" });
  expect(screen.getByLabelText("Line 1")).toContainElement(reopen);
  expect(read).toHaveBeenCalledExactlyOnceWith(checkout, row.threadId, { startLine: 1, line: 1 });
  read.mockRestore();
});

it("sends the keyboard selection in the discussion's first turn", async () => {
  const modelRequest = vi.fn(), discuss = vi.fn((anchor: CodeSelection, q: string) => { modelRequest(discussionFirstTurn({ anchor }, false, q)); return Promise.resolve(true); });
  const user = userEvent.setup(); render(<FileFixture discuss={discuss} />);
  act(() => { screen.getByLabelText(/File lines/).focus(); });
  await user.keyboard("{ArrowDown}{Shift>}{ArrowDown}{/Shift}c");
  await user.type(screen.getByRole("textbox", { name: "New selection discussion" }), "why?");
  await user.click(screen.getByRole("button", { name: "Discuss inline" }));
  expect(discuss).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ fullFile: { checkout }, code: "saved first\nsaved second" }), "why?");
  expect(modelRequest).toHaveBeenCalledWith(expect.stringContaining('"code":"saved first\\nsaved second"'));
});
