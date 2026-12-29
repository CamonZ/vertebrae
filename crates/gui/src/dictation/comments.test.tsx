import { StrictMode } from "react";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { DictationEvent, DictationUpdate } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import { ThreadWrites } from "../components/ChatWindow/workspace/githubReview/threadWrites";
import { GithubComposer } from "../components/ChatWindow/workspace/githubReview/GithubWriteControls";
import { holdDictation } from "./dictation";
import { closeEditors, draftNamed, editor, showEditors } from "../test/commentDesk";
import { listeners } from "../test/dictationBindings";
import { box, draftOf, settle } from "../test/dictationDesk";
import { calls, dictationCommands, messages, otherCommands } from "../test/providerBindings";
import { closeProviderChats, openProviderChats, showProviderChat } from "../test/providerChats";
import { required } from "../test/required";

vi.mock("../bindings", async () => (await import("../test/providerBindings")).providerBindings());
Element.prototype.scrollIntoView = vi.fn();

const chord = { key: "D", code: "KeyD", ctrlKey: true, shiftKey: true };
const lastSession = () => calls.filter(({ command }) => command === "startDictation").at(-1)?.args[0] as string;
async function emit(update: DictationUpdate, session_id = lastSession()) {
  const payload: DictationEvent = { session_id, update };
  act(() => { for (const listener of [...listeners]) listener({ event: "dictation-event", id: 1, payload }); });
  await settle();
}
const status = (value: "recording" | "transcribing" | "cancelled") => emit({ type: "status", status: value });
const release = async () => { fireEvent.keyUp(document.activeElement ?? document.body, { key: "Control" }); await settle(); };
const button = (name: string) => screen.getByRole("button", { name });
async function finish(text: string) {
  await status("transcribing");
  await emit({ type: "final", text });
}

const REPLY = "Read this carefully, then update the parser.";

async function openChat() {
  await openProviderChats("claude", { new: "", live: "main draft" });
  act(() => {
    useChatStore.setState(({ sessions }) => {
      const live = required(sessions.live);
      return { sessions: { ...sessions, live: { ...live, messages: [...live.messages, { kind: "assistant", itemId: "reply", text: REPLY, timestamp: "2026-01-01T00:00:01Z" }] } } };
    });
  });
  await showProviderChat("live");
  await screen.findByText(REPLY);
  await settle();
  calls.length = 0;
}
const transcript = () => screen.getByTestId("chat-messages-scroll");
function selectText(node: Node, start: number, end: number) {
  act(() => {
    if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    window.getSelection()?.setBaseAndExtent(node, start, node, end);
  });
  fireEvent.mouseUp(transcript());
}
const selectCarefully = () => { selectText(required(screen.getByText(REPLY).firstChild), 10, 19); };
const passage = () => screen.getByRole<HTMLTextAreaElement>("textbox", { name: "Comment on selected text" });
const noEditor = () => { expect(screen.queryByRole("textbox", { name: "Comment on selected text" })).toBeNull(); };

describe("a selected passage of the chat", () => {
  afterEach(async () => {
    window.getSelection()?.removeAllRanges();
    await closeProviderChats();
  });

  it("is commented on by voice, and queued and sent only by the user", async () => {
    await openChat();
    selectCarefully();
    expect(fireEvent.keyDown(document.body, chord)).toBe(false);
    fireEvent.keyDown(passage(), { ...chord, repeat: true });
    await settle();
    expect(passage()).toHaveFocus();
    expect(screen.getByRole("group", { name: "Add a comment to selected text" })).toHaveTextContent("carefully");
    await status("recording");
    await emit({ type: "partial", text: "why so" });
    expect(screen.getByTestId("dictation-preview")).toHaveTextContent("why so");
    await release();
    await finish("Why so careful?");

    expect(passage()).toHaveValue("Why so careful?");
    expect(passage()).toHaveFocus();
    expect(dictationCommands()).toEqual(["startDictation", "stopDictation"]);
    expect(otherCommands()).toEqual([]);
    expect(screen.queryByTestId("local-chat-pending-comment")).toBeNull();
    expect(draftOf("live")).toBe("main draft");

    fireEvent.keyDown(passage(), { key: "Enter", metaKey: true });
    noEditor();
    expect(screen.getAllByTestId("local-chat-pending-comment")).toHaveLength(1);
    expect(messages()).toEqual([]);

    // The same comment can be changed by voice.
    fireEvent.click(button("Comment 1 details"));
    fireEvent.click(button("Edit comment 1"));
    const edit = screen.getByTestId<HTMLTextAreaElement>("local-chat-comment-editor");
    edit.setSelectionRange(0, 3);
    fireEvent.keyDown(edit, chord);
    await settle();
    await status("recording");
    await release();
    await finish("How");
    expect(edit).toHaveValue("How so careful?");
    expect([edit.selectionStart, edit.selectionEnd]).toEqual([3, 3]);
    expect(draftOf("live")).toBe("main draft");
    fireEvent.click(button("Save comment 1"));
    expect(screen.getByTestId("local-chat-comment-body")).toHaveTextContent("How so careful?");
    expect(messages()).toEqual([]);
  });

  it("stops when the keys are released before the microphone is open", async () => {
    await openChat();
    selectCarefully();
    fireEvent.keyDown(document.body, chord);
    fireEvent.keyUp(document.body, { key: "D", code: "KeyD" });
    await settle();
    expect(dictationCommands()).toEqual(["startDictation", "stopDictation"]);
    await status("cancelled");
    expect(passage()).toHaveValue("");
  });

  it("yields to a focused text field, and does nothing without a passage that can be commented on", async () => {
    await openChat();
    selectCarefully();
    act(() => { box().focus(); });
    box().setSelectionRange(10, 10);
    fireEvent.keyDown(box(), chord);
    await settle();
    noEditor();
    await status("recording");
    await release();
    await finish("words");
    expect(draftOf("live")).toBe("main draft words");

    const other = document.body.appendChild(document.createElement("input"));
    other.focus();
    fireEvent.keyDown(other, chord);
    other.remove();
    selectText(required(screen.getByText("Earlier").firstChild), 0, 4);
    fireEvent.keyDown(document.body, chord);
    await settle();
    noEditor();
    expect(dictationCommands()).toEqual(["startDictation", "stopDictation"]);
  });

  it("keeps its comment when the chat is left, and hears no late result", async () => {
    await openChat();
    selectCarefully();
    fireEvent.keyDown(document.body, chord);
    await settle();
    await status("recording");
    const first = lastSession();
    await showProviderChat("new");
    await settle();
    expect(dictationCommands()).toEqual(["startDictation", "stopDictation"]);
    await finish("Kept");
    await emit({ type: "final", text: "late" }, first);
    expect([draftOf("new"), draftOf("live")]).toEqual(["", "main draft"]);

    await showProviderChat("live");
    selectCarefully();
    fireEvent.click(button("Add comment"));
    expect(passage()).toHaveValue("Kept");
    expect(passage().selectionStart).toBe(4);
  });

  it("explains a denied microphone and gives Escape to the recording first", async () => {
    await openChat();
    selectCarefully();
    fireEvent.click(button("Add comment"));
    fireEvent.change(passage(), { target: { value: "typed" } });
    fireEvent.click(button("Dictate comment"));
    await settle();
    await emit({ type: "error", error: "microphone_denied" });
    expect(screen.getByRole("alert")).toHaveTextContent("Microphone access is off");
    fireEvent.click(button("Try again"));
    await settle();
    await status("recording");
    fireEvent.keyDown(passage(), { key: "Escape" });
    await settle();
    expect(dictationCommands().at(-1)).toBe("cancelDictation");
    expect(passage()).toHaveValue("typed");
    fireEvent.keyDown(passage(), { key: "Escape" });
    noEditor();
    expect(screen.getByTestId("local-chat-window")).toBeInTheDocument();
  });
});

describe("two editors of one chat", () => {
  beforeEach(() => { calls.length = 0; });
  afterEach(closeEditors);

  it("say which is busy, and close only their own", async () => {
    showEditors(["one", "two"]);
    const [one, two] = [screen.getByRole("region", { name: "one" }), screen.getByRole("region", { name: "two" })];
    fireEvent.click(within(one).getByRole("button", { name: "Dictate comment" }));
    await settle();
    await status("recording");
    fireEvent.click(within(two).getByRole("button", { name: "Dictate comment" }));
    await settle();
    expect(within(two).getByRole("alert")).toHaveTextContent("still finishing");
    expect(within(two).queryByTestId("dictation-notice")).toBeNull();
    showEditors(["one"]);
    await settle();
    expect(dictationCommands()).toEqual(["startDictation"]);

    act(() => { within(one).getByRole("button", { name: "Stop dictation" }).focus(); });
    fireEvent.click(within(one).getByRole("button", { name: "Stop dictation" }));
    await finish("first");
    expect(editor("one")).toHaveValue("first");
    expect(editor("one")).toHaveFocus();
    expect(draftNamed("two").read()).toBe("");
  });

  it("goes on recording when the editor opens after the start", async () => {
    showEditors(["one"]);
    act(() => { holdDictation(draftNamed("two")); });
    showEditors(["one", "two"]);
    await settle();
    await status("recording");
    expect(dictationCommands()).toEqual(["startDictation"]);
    await release();
    await finish("second");
    expect([editor("one").value, editor("two").value]).toEqual(["", "second"]);
  });

  it("knows where repeated text was typed meanwhile", async () => {
    showEditors(["one"]);
    const one = editor("one");
    fireEvent.change(one, { target: { value: "aa" } });
    one.setSelectionRange(1, 1);
    fireEvent.click(button("Dictate comment"));
    await settle();
    await status("recording");
    one.setSelectionRange(2, 2);
    fireEvent(one, new InputEvent("beforeinput", { bubbles: true }));
    fireEvent.input(one, { target: { value: "aaa", selectionStart: 3, selectionEnd: 3 } });
    await finish("x");
    expect(one).toHaveValue("a x aa");
  });

  it("does not take focus from another field when the words arrive", async () => {
    showEditors(["one", "two"]);
    fireEvent.click(within(screen.getByRole("region", { name: "one" })).getByRole("button", { name: "Dictate comment" }));
    await settle();
    await status("recording");
    act(() => { editor("two").focus(); });
    await finish("first");
    expect(editor("one")).toHaveValue("first");
    expect(editor("two")).toHaveFocus();
  });
});

const PORT = { scope: "pr", shown: () => null, send: vi.fn(), reread: () => Promise.resolve(null) };

function openReply(store: ThreadWrites) {
  store.open("thread:1", "Thanks");
  return render(
    <StrictMode>
      <GithubComposer
        store={store} slotKey="thread:1" title="Reply on GitHub" audience="" textLabel="Reply" placeholder="" port={PORT} url={null}
        posts={[{ label: "Post reply", plan: { kind: "reply", threadId: "1", resolve: false } }]}
      />
    </StrictMode>
  );
}

describe("a reply on GitHub", () => {
  beforeEach(() => { calls.length = 0; });

  it("is dictated into its own store and never posted, and ends with its draft", async () => {
    const [store, sameThread] = [new ThreadWrites(), new ThreadWrites()];
    sameThread.open("thread:1", "Other chat");
    openReply(store);
    const reply = screen.getByRole("textbox", { name: "Reply" });
    act(() => { reply.focus(); });
    fireEvent.keyDown(reply, chord);
    await settle();
    await status("recording");
    await release();
    await finish("a lot");
    expect(store.slot("thread:1").draft).toContain("a lot");
    expect(sameThread.slot("thread:1").draft).toBe("Other chat");

    fireEvent.keyDown(reply, chord);
    await settle();
    await status("recording");
    fireEvent.click(button("Discard"));
    await waitFor(() => { expect(dictationCommands().at(-1)).toBe("cancelDictation"); });
    await emit({ type: "final", text: "late" });
    expect(store.slot("thread:1").draft).toBeNull();
    expect(PORT.send).not.toHaveBeenCalled();
    expect(otherCommands()).toEqual([]);
  });
});
