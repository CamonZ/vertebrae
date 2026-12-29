import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { commands, events, type DictationFailure } from "../bindings";
import { useGlassPanel } from "../hooks/useGlassPanel";
import {
  box, cancelledIds, caret, closeDesk, draftOf, emit, lastStarted, listening, microphone, openDesk, pressMicrophone,
  select, sent, settle, showChat, startedIds, stoppedIds, type,
} from "../test/dictationDesk";
import { deferred } from "../test/deferred";
import { render } from "../test/test-utils";

vi.mock("../bindings", async () => (await import("../test/dictationBindings")).dictationBindings());

afterEach(async () => {
  await closeDesk();
  vi.restoreAllMocks();
});

const status = (value: "starting" | "recording" | "transcribing" | "cancelled") =>
  emit(lastStarted(), { type: "status", status: value });
const final = (text: string) => emit(lastStarted(), { type: "final", text });
const listen = () => vi.spyOn(events.dictationEvent, "listen");
const chord = { key: "D", code: "KeyD", ctrlKey: true, shiftKey: true };
const button = (name: string) => screen.getByRole("button", { name });

async function record() {
  await pressMicrophone();
  await status("recording");
}

async function dictate(text: string) {
  await record();
  await pressMicrophone();
  await status("transcribing");
  await final(text);
}

describe("dictating with the microphone button", () => {
  it("shows each state, inserts the words at the caret and leaves sending to the user", async () => {
    openDesk({ a: "Please the tests" });
    select({ start: 6, end: 6 });
    expect(microphone()).toHaveAttribute("aria-pressed", "false");

    await pressMicrophone();
    expect(screen.getByTestId("dictation-status")).toHaveTextContent("Starting the microphone…");
    await status("recording");
    expect(screen.getByTestId("dictation-status")).toHaveTextContent("Listening…");
    expect(microphone()).toHaveAttribute("aria-pressed", "true");
    await emit(lastStarted(), { type: "partial", text: "run all" });
    expect(screen.getByTestId("dictation-preview")).toHaveTextContent("run all");
    expect(screen.getByTestId("dictation-status")).not.toHaveTextContent("run all");
    expect(box()).toHaveValue("Please the tests");

    await pressMicrophone();
    expect(stoppedIds()).toEqual([lastStarted()]);
    await status("transcribing");
    expect(screen.getByTestId("dictation-status")).toHaveTextContent("Transcribing…");
    expect(microphone()).toHaveAttribute("aria-disabled", "true");
    await final("run all");

    expect(box()).toHaveValue("Please run all the tests");
    expect(caret()).toEqual({ start: 14, end: 14 });
    expect(box()).toHaveFocus();
    expect(screen.queryByTestId("dictation-notice")).toBeNull();
    expect(sent.onSend).not.toHaveBeenCalled();
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(sent.onSend).toHaveBeenCalledTimes(1);
  });

  it("keeps the caret in the message box when the button is pressed", () => {
    openDesk({ a: "draft" });
    expect(fireEvent.mouseDown(microphone())).toBe(false);
  });

  it("adds to the end of a draft the user has not entered", async () => {
    openDesk({ a: "restored" });
    await dictate("draft");
    expect(draftOf("a")).toBe("restored draft");
  });

  it("puts words after a paste that starts like the text it replaced", async () => {
    openDesk({ a: "apple" });
    select({ start: 1, end: 1 });
    await record();
    select({ start: 0, end: 5 });
    type("apricot");
    await pressMicrophone();
    await status("transcribing");
    await final("jam");
    expect(draftOf("a")).toBe("apricot jam");
  });

  it("puts words in the empty box after the draft was sent meanwhile", async () => {
    openDesk({ a: "send this" });
    select({ start: 4, end: 9 });
    await record();
    select({ start: 0, end: 9 });
    type("");
    await pressMicrophone();
    await status("transcribing");
    await final("next one");
    expect(draftOf("a")).toBe("next one");
  });

  it("waits for an input method to finish composing", async () => {
    openDesk({ a: "" });
    select({ start: 0, end: 0 });
    await record();
    await pressMicrophone();
    await status("transcribing");
    fireEvent.compositionStart(box());
    type("か");
    await final("words");
    expect(box()).toHaveValue("か");
    fireEvent.compositionEnd(box());
    await act(async () => { await new Promise((resolve) => setTimeout(resolve)); });
    expect(box()).toHaveValue("か words");
  });
});

describe("holding the shortcut", () => {
  it("records while held and stops once on release", async () => {
    openDesk({ a: "" });
    select({ start: 0, end: 0 });
    expect(fireEvent.keyDown(box(), chord)).toBe(false);
    fireEvent.keyDown(box(), { ...chord, repeat: true });
    await settle();
    expect(startedIds()).toHaveLength(1);
    await status("recording");
    expect(stoppedIds()).toEqual([]);
    fireEvent.keyUp(box(), { key: "D", code: "KeyD" });
    fireEvent.keyUp(box(), { key: "Shift" });
    fireEvent.keyUp(box(), { key: "Control" });
    await settle();
    expect(stoppedIds()).toEqual([lastStarted()]);
    await status("transcribing");
    await final("held");
    expect(box()).toHaveValue("held");
  });

  it("stops when the window loses the keyboard", async () => {
    openDesk({ a: "" });
    fireEvent.keyDown(box(), chord);
    await settle();
    fireEvent.blur(window);
    await settle();
    expect(stoppedIds()).toEqual([lastStarted()]);
  });

  it("ignores ordinary typing, other chords and composition", async () => {
    openDesk({ a: "" });
    for (const event of [
      { key: "d", code: "KeyD" }, { ...chord, ctrlKey: false }, { ...chord, shiftKey: false },
      { ...chord, metaKey: true }, { ...chord, isComposing: true },
    ]) expect(fireEvent.keyDown(box(), event)).toBe(true);
    await settle();
    expect(startedIds()).toEqual([]);
  });
});

function ChatPanel({ onClose }: { onClose: () => void }) {
  useGlassPanel({ id: "chat", isOpen: true, onClose });
  return null;
}

describe("Escape", () => {
  it("cancels the dictation first, and closes the chat only when there is none", async () => {
    const onClose = vi.fn();
    render(<ChatPanel onClose={onClose} />);
    openDesk({ a: "draft" });
    await record();
    const id = lastStarted();
    fireEvent.keyDown(box(), { key: "Escape" });
    await settle();
    expect(cancelledIds()).toEqual([id]);
    expect(onClose).not.toHaveBeenCalled();
    await emit(id, { type: "final", text: "late" });
    expect(draftOf("a")).toBe("draft");
    expect(screen.queryByTestId("dictation-problem")).toBeNull();

    fireEvent.keyDown(box(), { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("belongs to an open dialog and to the input method", async () => {
    openDesk({ a: "" });
    await record();
    fireEvent.keyDown(box(), { key: "Escape", isComposing: true });
    render(<div role="dialog" />);
    fireEvent.keyDown(box(), { key: "Escape" });
    await settle();
    expect(cancelledIds()).toEqual([]);
  });
});

describe("problems", () => {
  it.each<[DictationFailure, RegExp]>([
    ["microphone_denied", /Microphone access is off/],
    ["microphone_unavailable", /No microphone found/],
    ["microphone_lost", /disconnected/],
    ["recognizer_unavailable", /no speech model/],
    ["recognizer_failed", /could not be transcribed/],
    ["audio_overrun", /could not keep up/],
  ])("explains %s, keeps the draft editable and can try again", async (error, message) => {
    openDesk({ a: "draft" });
    select({ start: 5, end: 5 });
    await pressMicrophone();
    await emit(lastStarted(), { type: "error", error });
    expect(screen.getByRole("alert")).toHaveTextContent(message);
    type("!");
    expect(draftOf("a")).toBe("draft!");

    fireEvent.click(button("Try again"));
    await settle();
    expect(startedIds()).toHaveLength(2);
    expect(screen.queryByRole("alert")).toBeNull();
    await status("recording");
    await pressMicrophone();
    await status("transcribing");
    await final("done");
    expect(draftOf("a")).toBe("draft! done");
  });

  it("keeps the selected text when nothing was said", async () => {
    openDesk({ a: "draft" });
    select({ start: 0, end: 5 });
    await dictate("  ");
    expect(screen.getByRole("alert")).toHaveTextContent("No speech was heard.");
    expect(draftOf("a")).toBe("draft");
    expect(caret()).toEqual({ start: 0, end: 5 });
    fireEvent.click(button("Dismiss"));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("reports a failed subscription or start without leaving a session behind", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    openDesk({ a: "" });
    listen().mockRejectedValueOnce(new Error("no events"));
    await pressMicrophone();
    expect(screen.getByRole("alert")).toHaveTextContent("Dictation could not be started");
    expect(startedIds()).toEqual([]);

    vi.spyOn(commands, "startDictation").mockResolvedValueOnce({ status: "error", error: "busy" });
    fireEvent.click(button("Try again"));
    await settle();
    expect(screen.getByRole("alert")).toHaveTextContent("still finishing");
    expect(listening()).toBe(0);
    expect(warn).toHaveBeenCalledTimes(1);
  });

  it("discards a session that could not be stopped", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    openDesk({ a: "" });
    await record();
    vi.spyOn(commands, "stopDictation").mockRejectedValueOnce(new Error("gone"));
    await pressMicrophone();
    expect(screen.getByRole("alert")).toBeVisible();
    expect(cancelledIds()).toEqual([lastStarted()]);
  });
});

describe("several chats", () => {
  it("stops recording when its chat is left, and explains why another cannot start yet", async () => {
    openDesk({ a: "first", b: "second" });
    await record();
    const id = lastStarted();
    showChat("b");
    await settle();
    expect(stoppedIds()).toEqual([id]);
    await status("transcribing");
    await pressMicrophone();
    expect(startedIds()).toEqual([id]);
    expect(screen.getByRole("alert")).toHaveTextContent("still finishing");
    await final("words");
    expect([draftOf("a"), draftOf("b")]).toEqual(["first words", "second"]);
  });
});

describe("requests to the service", () => {
  it("never overtake one another, so no microphone is left open", async () => {
    const started = deferred<{ status: "ok"; data: null }>();
    const cancelled = deferred<{ status: "ok"; data: null }>();
    openDesk({ a: "" });
    vi.spyOn(commands, "startDictation").mockReturnValueOnce(started.promise);
    vi.spyOn(commands, "cancelDictation").mockReturnValueOnce(cancelled.promise);
    await pressMicrophone();
    fireEvent.click(button("Cancel dictation"));
    await pressMicrophone();
    expect(cancelledIds()).toEqual([]);
    started.resolve({ status: "ok", data: null });
    await settle();
    expect(cancelledIds()).toEqual(startedIds());
    cancelled.resolve({ status: "ok", data: null });
    await settle();
    expect(startedIds()).toHaveLength(2);
  });

  it("does not start when cancelled while still subscribing", async () => {
    const subscribed = deferred<() => void>();
    const unlisten = vi.fn();
    openDesk({ a: "" });
    listen().mockReturnValueOnce(subscribed.promise);
    await pressMicrophone();
    fireEvent.click(button("Cancel dictation"));
    subscribed.resolve(unlisten);
    await settle();
    expect(startedIds()).toEqual([]);
    expect(unlisten).toHaveBeenCalledTimes(1);
  });

  it("keep what was said out of the console", async () => {
    const logs = (["log", "info", "debug", "warn", "error"] as const).map((name) =>
      vi.spyOn(console, name).mockImplementation(() => undefined));
    openDesk({ a: "" });
    await record();
    await emit(lastStarted(), { type: "partial", text: "secret" });
    await pressMicrophone();
    await status("transcribing");
    await final("secret");
    expect(draftOf("a")).toBe("secret");
    for (const log of logs) expect(JSON.stringify(log.mock.calls)).not.toContain("secret");
  });
});
