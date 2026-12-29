import { act, fireEvent, render, screen } from "@testing-library/react";
import type { FileProps } from "@pierre/diffs/react";
import { useRef, useState, type ContextType, type KeyboardEvent, type ReactNode } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import DocumentEditor from "../components/ChatWindow/workspace/DocumentEditor";
import { InlineSelectionDiscussion } from "../components/ChatWindow/SelectionDiscussionThread";
import { SelectionDiscussionContext } from "../components/ChatWindow/selectionDiscussionState";
import { SelectionDiscussions, captureCodeSelection } from "../components/ChatWindow/selectionDiscussions";
import { DiffReviewContext, type DiffReviewValue } from "../components/thread/toolChange/DiffReviewContext";
import type { ReviewAnnotation } from "../components/thread/toolChange/DiffCommentThread";
import { parsePatch } from "../components/thread/toolChange/diffLineMapper";
import { filePatch, numbered } from "../components/thread/toolChange/diffPatchBuilder.test.helpers";
import { useDiffComments } from "../hooks/useDiffComments";
import { emit, lastStarted, settle, startedIds, stoppedIds } from "../test/dictationDesk";
import { required } from "../test/required";
import { DraftOwnerContext, forgetCommentDrafts } from "./drafts";

vi.mock("../bindings", async () => (await import("../test/dictationBindings")).dictationBindings());
vi.mock("@pierre/diffs/react", async (orig) => ({
  ...(await orig<typeof import("@pierre/diffs/react")>()),
  File: (props: FileProps<ReviewAnnotation, undefined>) =>
    props.lineAnnotations?.map((a) => <div key={a.lineNumber} aria-label={`Line ${String(a.lineNumber)}`}>{props.renderAnnotation?.(a, props.file)}</div>),
}));

const chord = { key: "D", code: "KeyD", ctrlKey: true, shiftKey: true };
const OWNER = { id: "chat", chatId: null };
const before = numbered("l", 20);
const files = parsePatch(filePatch({ path: "f.ts", before, after: [...before.slice(0, 5), "X", ...before.slice(5)] }));

async function dictate(text: string) {
  await emit(lastStarted(), { type: "status", status: "recording" });
  fireEvent.keyUp(document.activeElement ?? document.body, { key: "Shift" });
  await settle();
  await emit(lastStarted(), { type: "status", status: "transcribing" });
  await emit(lastStarted(), { type: "final", text });
}

afterEach(() => { forgetCommentDrafts(OWNER.id); vi.clearAllMocks(); });

const addComment = vi.fn();
const REVIEW: DiffReviewValue = {
  comments: [], placements: [], worktree: null, focus: null, addComment, updateComment: vi.fn(), removeComment: vi.fn(),
};
function Diff() {
  const diff = useDiffComments({ kind: "worktree" }, files);
  return (
    <div {...diff.keyboardProps}>
      {diff.annotationsFor("f.ts").map((a) => <div key={a.lineNumber}>{diff.renderAnnotation(a)}</div>)}
    </div>
  );
}
const inReview = (children: ReactNode) => (
  <DraftOwnerContext.Provider value={OWNER}><DiffReviewContext.Provider value={REVIEW}>{children}</DiffReviewContext.Provider></DraftOwnerContext.Provider>
);

describe("selected lines of a diff", () => {
  const lines = () => screen.getByRole("group", { name: "Code diff selection" });
  const comment = () => screen.getByRole("textbox", { name: "New diff comment" });
  const key = (name: string, init = {}) => fireEvent.keyDown(lines(), { key: name, ...init });

  it("are commented on by voice at their range, with each range's text apart", async () => {
    render(inReview(<Diff />));
    act(() => { lines().focus(); });
    fireEvent.keyDown(lines(), chord);
    await settle();
    expect(startedIds()).toEqual([]);

    key("ArrowDown"); key("ArrowDown"); key("ArrowDown", { shiftKey: true });
    expect(fireEvent.keyDown(lines(), chord)).toBe(false);
    expect(comment()).toHaveFocus();
    fireEvent.keyDown(comment(), { ...chord, repeat: true });
    await settle();
    await dictate("Why X?");
    expect(startedIds()).toHaveLength(1);
    expect(stoppedIds()).toHaveLength(1);
    expect(comment()).toHaveValue("Why X?");
    expect(addComment).not.toHaveBeenCalled();

    // Closed without a comment, another range starts empty and this one has its text again.
    fireEvent.keyDown(comment(), { key: "Escape" });
    key("ArrowDown"); key("c");
    expect(comment()).toHaveValue("");
    fireEvent.keyDown(comment(), { key: "Escape" });
    // Opening a comment ignores moves of the cursor for a moment.
    await act(() => new Promise((resolve) => { setTimeout(resolve); }));
    key("ArrowUp"); key("ArrowUp"); key("ArrowDown", { shiftKey: true }); key("c");
    expect(comment()).toHaveValue("Why X?");
    fireEvent.keyDown(comment(), { key: "Enter", metaKey: true });
    const [added] = required(addComment.mock.calls[0]) as [{ body: string; span: { startLine: number; endLine: number } }];
    expect(added.body).toBe("Why X?");
    expect(added.span.endLine - added.span.startLine).toBe(1);
    expect(screen.queryByRole("textbox")).toBeNull();
  });

  it("give Escape to the recording, although the editor is a dialog", async () => {
    render(inReview(<Diff />));
    act(() => { lines().focus(); });
    key("ArrowDown"); key("c");
    fireEvent.change(comment(), { target: { value: "typed" } });
    fireEvent.click(screen.getByRole("button", { name: "Dictate comment" }));
    await settle();
    fireEvent.keyDown(comment(), { key: "Escape" });
    await settle();
    expect(comment()).toHaveValue("typed");
    expect(screen.queryByTestId("dictation-notice")).toBeNull();
    fireEvent.keyDown(comment(), { key: "Escape" });
    expect(screen.queryByRole("textbox")).toBeNull();
  });
});

type Discussion = NonNullable<ContextType<typeof SelectionDiscussionContext>>;
const discussionValue = (controller: SelectionDiscussions, overrides: Partial<Discussion> = {}): Discussion => ({
  ...controller.getSnapshot(), canAsk: true, canAskFullFile: true, select: vi.fn(), discuss: vi.fn(() => Promise.resolve(true)),
  reopen: vi.fn(), send: vi.fn(), attach: vi.fn(), cancel: vi.fn(), deleteDiscussion: vi.fn(() => Promise.resolve()),
  toggleCollapsed: vi.fn(), focusTaken: vi.fn(), attachThread: vi.fn(),
  draft: (id) => controller.draft(id), setDraft: (id, draft) => { controller.setDraft(id, draft); }, subscribeDrafts: controller.subscribeDrafts,
  link: vi.fn(() => Promise.resolve()), unlink: vi.fn(() => Promise.resolve()), focusRequest: null, collapsed: new Set(), anchorError: null,
  ...overrides,
});

it("dictates about lines of a complete file, unless its text is being edited", async () => {
  const discuss = vi.fn(() => Promise.resolve(true));
  const value = discussionValue(new SelectionDiscussions(), { discuss });
  render(
    <DraftOwnerContext.Provider value={OWNER}>
      <SelectionDiscussionContext.Provider value={value}>
        <DocumentEditor path="a.txt" contents={"first\nsecond\nthird"} onChange={() => {}} dirty={false} discussionSource={{ checkout: "/w", turn: null }} />
      </SelectionDiscussionContext.Provider>
    </DraftOwnerContext.Provider>
  );
  const file = screen.getByLabelText(/File lines/);
  act(() => { file.focus(); });
  fireEvent.keyDown(file, { key: "ArrowDown" });
  fireEvent.keyDown(file, { key: "ArrowDown", shiftKey: true });
  fireEvent.keyDown(file, chord);
  await settle();
  await dictate("why?");
  const question = screen.getByRole("textbox", { name: "New selection discussion" });
  expect(question).toHaveValue("why?");
  expect(discuss).not.toHaveBeenCalled();
  fireEvent.keyDown(question, { key: "Enter", metaKey: true });
  await settle();
  expect(discuss).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({ startLine: 1, endLine: 2 }), "why?");
});

function ShadowField({ onPress }: { onPress: (event: KeyboardEvent) => void }) {
  const host = useRef<HTMLDivElement>(null);
  return <div ref={host} data-testid="host" tabIndex={0} onKeyDown={onPress} />;
}

it("leaves the shortcut to an editable field inside a shadow root", async () => {
  const { dictateSelection } = await import("./useDraftDictation");
  const open = vi.fn(() => null);
  render(<ShadowField onPress={(event) => { dictateSelection(event.nativeEvent, open); }} />);
  const host = screen.getByTestId("host");
  const field = document.createElement("div");
  field.setAttribute("contenteditable", "true");
  host.attachShadow({ mode: "open" }).append(field);
  field.dispatchEvent(new KeyboardEvent("keydown", { ...chord, bubbles: true, composed: true }));
  expect(open).not.toHaveBeenCalled();
  fireEvent.keyDown(host, chord);
  expect(open).toHaveBeenCalledOnce();
});

function Threads({ controller, send }: { controller: SelectionDiscussions; send: Discussion["send"] }) {
  const [value] = useState(() => discussionValue(controller, { send }));
  return (
    <DraftOwnerContext.Provider value={OWNER}>
      <SelectionDiscussionContext.Provider value={value}>
        {["inline", "side"].map((place) => (
          <section key={place} aria-label={place}><InlineSelectionDiscussion threadId={required(value.threads[0]).id} /></section>
        ))}
      </SelectionDiscussionContext.Provider>
    </DraftOwnerContext.Provider>
  );
}

it("dictates a follow-up question to a discussion that two places show, and keeps it when both close", async () => {
  const controller = new SelectionDiscussions();
  const anchor = required(captureCodeSelection(required(files[0]), { start: 6, end: 6, side: "additions" }, { kind: "worktree", wholeBranch: false }));
  const id = controller.ask(anchor, "d1", { originalBlobId: "b", originalCommitId: "c" });
  const send = vi.fn();
  const view = render(<Threads controller={controller} send={send} />);
  const questions = () => screen.getAllByRole<HTMLTextAreaElement>("textbox", { name: "Ask about selected code" });
  const [inline] = questions();
  act(() => { required(inline).focus(); });
  fireEvent.keyDown(required(inline), chord);
  await settle();
  await dictate("and this?");
  expect(questions().map(({ value }) => value)).toEqual(["and this?", "and this?"]);
  expect(inline).toHaveFocus();

  fireEvent.keyDown(required(inline), chord);
  await settle();
  await emit(lastStarted(), { type: "status", status: "recording" });
  view.unmount();
  await settle();
  expect(stoppedIds()).toHaveLength(2);
  await emit(lastStarted(), { type: "final", text: "Really?" });
  expect(controller.draft(id).question).toBe("and this? Really?");
  expect(send).not.toHaveBeenCalled();
  controller.remove(id);
  controller.setDraft(id, { question: "late", comments: [] });
  expect(controller.draft(id).question).toBe("");
});
