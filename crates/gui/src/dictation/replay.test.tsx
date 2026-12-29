import { readFileSync } from "node:fs";
import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { listeners } from "../test/dictationBindings";
import { DictationReplay, replaySetup } from "../test/dictationReplay";
import { box, draftOf, pressMicrophone, select, type } from "../test/dictationDesk";
import { answers, calls, dictationCommands, messages, otherCommands } from "../test/providerBindings";
import { closeProviderChats, openProviderChats, PROVIDER_NAMES, showProviderChat } from "../test/providerChats";
import { required } from "../test/required";

/**
 * Recorded speech through production audio processing, the real Parakeet model,
 * the session service and the chat window. `scripts/verify-dictation.py` runs
 * this and fails if anything is missing. Elsewhere it is skipped.
 */

vi.mock("../bindings", async () => (await import("../test/providerBindings")).providerBindings());
Element.prototype.scrollIntoView = vi.fn();

const setup = replaySetup();
const ENGLISH = "The Internet combines elements of both mass and interpersonal communication.";
const SPANISH = "Los luchadores compañeros de Luna también le rindieron homenaje.";
const words = (text: string) => text.toLowerCase().match(/[\p{L}\p{N}]+/gu) ?? [];
const SLOW = { timeout: 30_000 };

let replay: DictationReplay;

beforeEach(() => {
  if (!setup) return;
  let id = 0;
  replay = new DictationReplay(setup, (payload) => {
    act(() => { for (const listener of [...listeners]) listener({ event: "dictation-event", id: ++id, payload }); });
  });
  Object.assign(answers, { startDictation: replay.start, stopDictation: replay.stop, cancelDictation: replay.cancel });
});

afterEach(async () => {
  if (!setup) return;
  await closeProviderChats();
  Object.assign(answers, { startDictation: undefined, stopDictation: undefined, cancelDictation: undefined });
  await replay.close();
});

const statusIs = (text: string) =>
  waitFor(() => { expect(screen.getByTestId("dictation-status")).toHaveTextContent(text); }, SLOW);
const idle = () => waitFor(() => { expect(screen.queryByTestId("dictation-status")?.textContent ?? "").toBe(""); }, SLOW);

async function record(recording: string) {
  await replay.load(recording);
  await pressMicrophone();
  await statusIs("Listening…");
  await replay.heard();
}
async function dictate(recording: string) {
  await record(recording);
  await pressMicrophone();
  await waitFor(() => {
    expect(replay.events.at(-1)?.update.type).toBe("final");
  }, SLOW);
  await idle();
}
const pause = () => act(async () => { await new Promise((resolve) => setTimeout(resolve, 400)); });

/** Neither audio nor words may be in the log, and no audio anywhere else. */
function expectPrivate(recording: string) {
  expect(replay.log).toContain("ready");
  for (const { update } of replay.events) {
    expect(Object.keys(update).every((key) => ["type", "status", "text", "error"].includes(key))).toBe(true);
    if ("text" in update && update.text) expect(replay.log).not.toContain(update.text);
  }
  expect(replay.files()).toEqual([]);

  const audio = readFileSync(required(required(setup).recordings[recording]));
  const stored = Array.from({ length: localStorage.length }, (_, index) => localStorage.getItem(localStorage.key(index) ?? ""));
  const kept = JSON.stringify([calls, stored]);
  // From the middle of the speech, at each alignment of base64.
  for (const at of [0, 1, 2]) {
    const encoded = audio.subarray(audio.length / 2 + at, audio.length / 2 + at + 30).toString("base64");
    for (const text of [kept, replay.log]) expect(text).not.toContain(encoded);
  }
  for (const text of [kept, replay.log]) expect(text).not.toMatch(/(-?\d+(\.\d+)?,\s*){50}/);
}

const CHATS = [
  { id: "new", recording: "english", before: "", said: ENGLISH, command: "createLocalChatSession" },
  { id: "live", recording: "spanish", before: "Traduce:", said: SPANISH, command: "sendLocalChatMessage" },
] as const;

describe.skipIf(!setup).each(PROVIDER_NAMES)("recorded speech to %s", (provider) => {
  it.each(CHATS)("becomes the $id chat's draft, and is sent once by the user", async ({ id, recording, before, said, command }) => {
    await openProviderChats(provider, { new: "", live: before });
    await showProviderChat(id);
    await pause();
    calls.length = 0;

    await dictate(recording);
    await pause();
    expect(words(draftOf(id))).toEqual(words(`${before} ${said}`));
    expect(draftOf(id).startsWith(before)).toBe(true);
    expect(dictationCommands()).toEqual(["startDictation", "stopDictation"]);
    expect(otherCommands()).toEqual([]);

    const draft = draftOf(id);
    select({ start: draft.length, end: draft.length });
    type(" OK?");
    expect(messages()).toEqual([]);
    fireEvent.keyDown(box(), { key: "Enter" });
    await pause();
    expect(messages()).toEqual([{ command, text: `${draft} OK?` }]);
    expectPrivate(recording);
  }, 60_000);

  it("changes no draft for denied access, silence or a cancelled recording, and then works", async () => {
    await openProviderChats(provider, { new: "First:", live: "second" });
    const drafts = () => [draftOf("new"), draftOf("live")];
    await pause();
    calls.length = 0;

    await replay.load("silence");
    await replay.allowMicrophone(false);
    await pressMicrophone();
    await waitFor(() => { expect(screen.getByRole("alert")).toHaveTextContent("Microphone access is off"); }, SLOW);
    await replay.allowMicrophone(true);

    await dictate("silence");
    expect(screen.getByRole("alert")).toHaveTextContent("No speech was heard");
    await record("english");
    fireEvent.keyDown(box(), { key: "Escape" });
    await idle();
    expect(drafts()).toEqual(["First:", "second"]);

    // Leaving the chat stops the recording. Its words still go to the first draft.
    await record("english");
    await showProviderChat("live");
    await waitFor(() => { expect(draftOf("new")).not.toBe("First:"); }, SLOW);
    await pause();
    expect(words(draftOf("new"))).toEqual(words(`First: ${ENGLISH}`));
    expect(draftOf("live")).toBe("second");
    expect(messages()).toEqual([]);
    expect(replay.events.filter(({ update }) => update.type === "final")).toHaveLength(2);
    expectPrivate("english");
  }, 60_000);
});
