import { act, fireEvent, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { commands } from "../bindings";
import {
  box, closeDesk, draftOf, emit, lastStarted, openDesk, pressMicrophone, sent, settle, showChat, stoppedIds, voiceIds,
} from "../test/dictationDesk";
import { deferred } from "../test/deferred";

vi.mock("../bindings", async () => (await import("../test/dictationBindings")).dictationBindings());

afterEach(async () => {
  await closeDesk();
  vi.restoreAllMocks();
});

const status = (value: "recording" | "transcribing") => emit(lastStarted(), { type: "status", status: value });
const final = (text: string) => emit(lastStarted(), { type: "final", text });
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

describe("the stage in the composer", () => {
  const wait = (ms: number) => act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
  const loud = (sequence: number) => ({ sequence, level: 255, flux: 0, bands: [] });

  it("stops with its own control, and gives a keyboard user's focus back", async () => {
    openDesk({ a: "draft" });
    await record();
    act(() => { button("Stop dictation").focus(); });
    fireEvent.click(button("Stop dictation"));
    await settle();
    expect(stoppedIds()).toEqual([lastStarted()]);
    expect(box()).toHaveFocus();
    await status("transcribing");
    expect(button("Stop dictation")).toBeDisabled();
    await final("words");
    expect(draftOf("a")).toBe("draft words");
    expect(sent.onSend).not.toHaveBeenCalled();
  });

  it("counts the time from the open microphone until the stop", async () => {
    const now = vi.spyOn(Date, "now").mockReturnValue(1_000_000);
    openDesk({ a: "" });
    await pressMicrophone();
    now.mockReturnValue(1_005_000);
    await status("recording");
    expect(screen.getByRole("timer")).toHaveTextContent("0:00");
    now.mockReturnValue(1_067_900);
    await wait(300);
    expect(screen.getByRole("timer")).toHaveTextContent("1:02");
    await status("transcribing");
    now.mockReturnValue(1_090_000);
    await wait(300);
    expect(screen.getByRole("timer")).toHaveTextContent("1:02");
  });

  it("asks for one frame at a time, and hears its own session only", async () => {
    const answer = deferred<Awaited<ReturnType<(typeof commands)["dictationVoice"]>>>();
    vi.spyOn(commands, "dictationVoice").mockReturnValueOnce(answer.promise);
    openDesk({ a: "" });
    await pressMicrophone();
    expect(voiceIds().length).toBe(0);
    await status("recording");
    await wait(150);
    expect(voiceIds()).toEqual([lastStarted()]);
    answer.resolve({ status: "ok", data: loud(3) });
    await settle();
    expect(screen.getByRole("meter")).toHaveAttribute("aria-valuenow", "5");
    // Nothing new was heard, and the recording goes on.
    await wait(150);
    expect(voiceIds().length).toBeGreaterThan(2);
    expect(voiceIds().length).toBeLessThan(8);
    expect(stoppedIds()).toEqual([]);
  });

  it.each(["stop", "Escape", "failure", "another chat"])("no longer asks after %s, and drops a late answer", async (end) => {
    openDesk({ a: "draft", b: "" });
    await record();
    const answer = deferred<Awaited<ReturnType<(typeof commands)["dictationVoice"]>>>();
    vi.spyOn(commands, "dictationVoice").mockReturnValueOnce(answer.promise);
    await wait(60);
    if (end === "stop") await status("transcribing");
    else if (end === "Escape") fireEvent.keyDown(box(), { key: "Escape" });
    else if (end === "failure") await emit(lastStarted(), { type: "error", error: "microphone_lost" });
    else showChat("b");
    await settle();
    const before = voiceIds().length;
    answer.resolve({ status: "ok", data: loud(9) });
    await wait(120);
    expect(voiceIds().length).toBe(before);
    expect(screen.queryByRole("meter")?.getAttribute("aria-valuenow") ?? "0").toBe("0");
    expect(draftOf("a")).toBe("draft");
    expect(sent.onSend).not.toHaveBeenCalled();
  });

  it("goes on without a picture when the voice cannot be had", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    vi.spyOn(commands, "dictationVoice").mockRejectedValueOnce(new Error("gone"));
    openDesk({ a: "" });
    await dictate("words");
    expect(draftOf("a")).toBe("words");
    expect(warn).toHaveBeenCalledTimes(1);
  });
});
