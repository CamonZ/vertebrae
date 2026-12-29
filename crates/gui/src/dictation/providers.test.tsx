import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { DictationEvent, DictationUpdate } from "../bindings";
import { listeners } from "../test/dictationBindings";
import { box, draftOf, pressMicrophone, select, settle, type } from "../test/dictationDesk";
import { answers, calls, dictationCommands, messages, otherCommands } from "../test/providerBindings";
import { closeProviderChats, openProviderChats, PROVIDER_NAMES, showProviderChat } from "../test/providerChats";

vi.mock("../bindings", async () => (await import("../test/providerBindings")).providerBindings());
Element.prototype.scrollIntoView = vi.fn();

afterEach(async () => {
  await closeProviderChats();
  vi.restoreAllMocks();
});

const lastSession = () => calls.filter(({ command }) => command === "startDictation").at(-1)?.args[0] as string;
async function emit(update: DictationUpdate, session_id = lastSession()) {
  const payload: DictationEvent = { session_id, update };
  act(() => { for (const listener of [...listeners]) listener({ event: "dictation-event", id: 1, payload }); });
  await settle();
}
const status = (value: "recording" | "transcribing") => emit({ type: "status", status: value });

async function record() {
  await pressMicrophone();
  await status("recording");
}
async function dictate(text: string) {
  await record();
  await emit({ type: "partial", text: "a preview" });
  await pressMicrophone();
  await status("transcribing");
  await emit({ type: "final", text });
}
/** Longer than the app waits before it starts a provider ahead of a message. */
const pause = () => act(async () => { await new Promise((resolve) => setTimeout(resolve, 400)); });

const CHATS = [
  { id: "new", before: "", dictated: "Run the tests", command: "createLocalChatSession" },
  { id: "live", before: "Please", dictated: "Please Run the tests", command: "sendLocalChatMessage" },
] as const;

describe.each(PROVIDER_NAMES)("dictating to %s", (provider) => {
  it.each(CHATS)("fills the $id chat's draft, and sends one message when asked", async ({ id, before, dictated, command }) => {
    await openProviderChats(provider, { new: "", live: before });
    await showProviderChat(id);
    await settle();
    calls.length = 0;

    await dictate("Run the tests");
    await pause();
    expect(draftOf(id)).toBe(dictated);
    expect(dictationCommands()).toEqual(["startDictation", "stopDictation"]);
    expect(otherCommands()).toEqual([]);

    select({ start: dictated.length, end: dictated.length });
    type(" twice");
    expect(messages()).toEqual([]);
    fireEvent.keyDown(box(), { key: "Enter" });
    await pause();
    expect(messages()).toEqual([{ command, text: `${dictated} twice` }]);
    expect(draftOf(id)).toBe("");
  });

  it("keeps both drafts through denial, silence, cancellation and a switch, and can try again", async () => {
    await openProviderChats(provider, { new: "first", live: "second" });
    await settle();
    calls.length = 0;
    const drafts = () => [draftOf("new"), draftOf("live")];

    await pressMicrophone();
    await emit({ type: "error", error: "microphone_denied" });
    expect(screen.getByRole("alert")).toHaveTextContent("Microphone access is off");
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await settle();
    await status("recording");
    await pressMicrophone();
    await status("transcribing");
    await emit({ type: "final", text: "" });
    expect(screen.getByRole("alert")).toHaveTextContent("No speech was heard");
    expect(drafts()).toEqual(["first", "second"]);

    await record();
    const cancelled = lastSession();
    fireEvent.keyDown(box(), { key: "Escape" });
    await settle();
    await record();
    await emit({ type: "final", text: "stale" }, cancelled);
    expect(drafts()).toEqual(["first", "second"]);

    await showProviderChat("live");
    await settle();
    await status("transcribing");
    await emit({ type: "final", text: "words" });
    await pause();
    expect(drafts()).toEqual(["first words", "second"]);
    expect(messages()).toEqual([]);
    expect(calls.map(({ command }) => command)).not.toContain("prewarmLocalChatSession");
  });

  it("transcribes when the provider cannot be reached, and shows the failed message", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => undefined);
    answers.sendLocalChatMessage = () => Promise.resolve({ status: "error", error: { message: "offline" } });
    try {
      await openProviderChats(provider, { new: "", live: "" });
      await showProviderChat("live");
      await dictate("said offline");
      expect(draftOf("live")).toBe("said offline");
      fireEvent.keyDown(box(), { key: "Enter" });
      await pause();
      expect(messages()).toEqual([{ command: "sendLocalChatMessage", text: "said offline" }]);
      expect(screen.getByText("said offline")).toBeVisible();
      expect(screen.getByTestId("local-chat-window")).toHaveTextContent("Error");
    } finally {
      delete answers.sendLocalChatMessage;
    }
  });
});
