import { fireEvent } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";
import { useChatStore } from "../stores/chatStore";
import {
  box, cancelledIds, caret, closeDesk, closeTab, draftOf, emit, lastStarted, listening, openDesk, pressMicrophone, select, sent,
  settle, showChat, startedIds, stoppedIds, type,
} from "../test/dictationDesk";
import { drawRange, expectTranscript, TRANSCRIPTS, WORDS } from "../test/draftOracle";

vi.mock("../bindings", async () => (await import("../test/dictationBindings")).dictationBindings());

const CHATS = ["a", "b", "c"] as const;
type Chat = (typeof CHATS)[number];
const STEPS = [
  "type", "type", "type", "move caret", "advance", "advance", "advance", "advance", "advance",
  "press microphone", "preview", "stale final", "fail", "escape", "switch", "close", "reopen",
] as const;

/**
 * A dictation as the test understands it: the draft as the pieces around the
 * captured selection. Edits splice the pieces, so no position is ever moved.
 */
interface Dictation {
  id: string;
  chat: Chat;
  left: string;
  selected: string;
  right: string;
  phase: "starting" | "recording" | "transcribing";
}

class Desk {
  readonly drafts: Record<Chat, string>;
  open: Chat[] = [...CHATS];
  shown: Chat = "a";
  caret: { start: number; end: number } | null = null;
  dictation: Dictation | null = null;
  readonly ended: string[] = [];
  readonly stopped = new Set<string>();
  readonly cancelled = new Set<string>();

  constructor(private readonly tc: TestCase) {
    const text = () => tc.draw(gs.arrays(gs.sampledFrom(WORDS), { maxSize: 6 })).join("");
    this.drafts = { a: text(), b: text(), c: text() };
    openDesk(this.drafts);
  }

  private finish() {
    if (this.dictation) this.ended.push(this.dictation.id);
    this.dictation = null;
  }

  private leave() {
    const { dictation } = this;
    this.caret = null;
    if (dictation?.chat !== this.shown || dictation.phase === "transcribing") return;
    this.stopped.add(dictation.id);
  }

  private typeText() {
    const { start, end } = caret();
    const typed = this.tc.draw(gs.sampledFrom([...WORDS, ""]));
    const before = this.drafts[this.shown];
    const after = before.slice(0, start) + typed + before.slice(end);
    const { dictation } = this;
    if (dictation?.chat === this.shown && after !== before) {
      const { left, selected, right } = dictation;
      const selectionEnd = left.length + selected.length;
      if (end <= left.length) dictation.left = left.slice(0, start) + typed + left.slice(end);
      else if (start >= selectionEnd)
        dictation.right = right.slice(0, start - selectionEnd) + typed + right.slice(end - selectionEnd);
      else Object.assign(dictation, { left: before.slice(0, start) + typed, selected: "", right: before.slice(end) });
    }
    this.drafts[this.shown] = after;
    type(typed);
    this.caret = { start: start + typed.length, end: start + typed.length };
  }

  private async press() {
    const { dictation, shown } = this;
    const range = caret();
    const started = startedIds().length;
    await pressMicrophone();
    if (dictation) {
      if (dictation.chat === shown && dictation.phase !== "transcribing") this.stopped.add(dictation.id);
      expect(startedIds()).toHaveLength(started);
      return;
    }
    expect(startedIds()).toHaveLength(started + 1);
    const text = this.drafts[shown];
    // A box the user never entered has no caret, so the words go to the end.
    const at = this.caret ? range : { start: text.length, end: text.length };
    this.dictation = {
      id: lastStarted(), chat: shown, phase: "starting",
      left: text.slice(0, at.start), selected: text.slice(at.start, at.end), right: text.slice(at.end),
    };
  }

  private async final() {
    const { dictation } = this;
    if (dictation?.phase !== "transcribing") return;
    const transcript = this.tc.draw(gs.sampledFrom(TRANSCRIPTS));
    const { chat, left, selected, right } = dictation;
    const before = this.caret;
    await emit(dictation.id, { type: "final", text: transcript });
    this.finish();
    if (!transcript.trim()) return;

    const inserted = expectTranscript(draftOf(chat), { left, right, transcript });
    this.drafts[chat] = left + inserted + right;
    if (chat === this.shown && before) this.expectCaret(before, { left, selected, inserted });
    if (chat === this.shown && before) this.caret = caret();
  }

  /** The caret stays with the text it was next to, or follows the words inserted there. */
  private expectCaret(
    before: { start: number; end: number },
    { left, selected, inserted }: { left: string; selected: string; inserted: string }
  ) {
    const old = left + selected;
    const behind = (left + inserted).length;
    const now = caret();
    if (before.start === before.end) {
      if (before.end < left.length) expect(now).toEqual(before);
      else if (before.end >= old.length) expect(now.end - behind).toBe(before.end - old.length);
      else expect([left.length, behind]).toContain(now.end);
      expect(now.start).toBe(now.end);
    } else if (before.end <= left.length) expect(now).toEqual(before);
    else if (before.start >= old.length)
      expect([now.start - behind, now.end - behind]).toEqual([before.start - old.length, before.end - old.length]);
    else if (before.start === left.length && before.end === old.length) expect(now).toEqual({ start: behind, end: behind });
  }

  private async status(phase: "recording" | "transcribing") {
    if (!this.dictation) return;
    this.dictation.phase = phase;
    await emit(this.dictation.id, { type: "status", status: phase });
  }

  /** The service answers a stop: a recording is transcribed, anything earlier is cancelled. */
  private async answerStop() {
    const { dictation } = this;
    if (!dictation || !this.stopped.has(dictation.id) || dictation.phase === "transcribing") return;
    if (dictation.phase === "recording") {
      await this.status("transcribing");
      return;
    }
    await emit(dictation.id, { type: "status", status: "cancelled" });
    this.finish();
  }

  /** The next thing that happens when a dictation goes well. */
  private async advance() {
    if (this.dictation?.phase === "starting") await this.status("recording");
    else if (this.dictation?.phase === "transcribing") await this.final();
    else await this.press();
  }

  private cancel() {
    if (this.dictation) this.cancelled.add(this.dictation.id);
    this.finish();
  }

  private async previewWords() {
    const { dictation } = this;
    if (dictation && dictation.phase !== "starting") await emit(dictation.id, { type: "partial", text: "PREVIEW" });
  }

  private async lateResults() {
    const id = this.ended.length ? this.tc.draw(gs.sampledFrom(this.ended)) : "unknown";
    await emit(id, { type: "partial", text: "STALE" });
    await emit(id, { type: "final", text: "STALE" });
    await emit(id, { type: "error", error: "recognizer_failed" });
  }

  private async fail() {
    if (this.dictation) await emit(this.dictation.id, { type: "error", error: "microphone_lost" });
    this.finish();
  }

  private moveCaret() {
    const range = drawRange(this.tc, this.drafts[this.shown]);
    select(range);
    this.caret = range;
  }

  private escape() {
    fireEvent.keyDown(box(), { key: "Escape" });
    if (this.dictation?.chat === this.shown) this.cancel();
  }

  private showTab(chat: Chat) {
    if (chat === this.shown) return;
    this.leave();
    if (!this.open.includes(chat)) this.open.push(chat);
    this.shown = chat;
    showChat(chat);
  }

  private close(chat: Chat) {
    if (this.open.length === 1 || !this.open.includes(chat)) return;
    if (this.dictation?.chat === chat) this.cancel();
    this.open = this.open.filter((id) => id !== chat);
    closeTab(chat);
    if (chat !== this.shown) return;
    this.caret = null;
    const { order, activeId } = useChatStore.getState().paneLayout;
    const pane = order.find(({ id }) => id === activeId);
    if (!pane || pane.kind === "run") throw new Error("no chat is shown");
    this.shown = pane.sessionId as Chat;
  }

  private readonly steps: Record<(typeof STEPS)[number], (chat: Chat) => void | Promise<void>> = {
    type: () => { this.typeText(); },
    "move caret": () => { this.moveCaret(); },
    advance: () => this.advance(),
    "press microphone": () => this.press(),
    preview: () => this.previewWords(),
    "stale final": () => this.lateResults(),
    fail: () => this.fail(),
    escape: () => { this.escape(); },
    switch: (chat) => { if (this.open.includes(chat)) this.showTab(chat); },
    close: (chat) => { this.close(chat); },
    reopen: (chat) => { this.showTab(chat); },
  };

  async step(kind: (typeof STEPS)[number]) {
    await this.steps[kind](this.tc.draw(gs.sampledFrom([...CHATS])));
    await settle();
    await this.answerStop();
  }

  check() {
    for (const chat of CHATS) expect(draftOf(chat)).toBe(this.drafts[chat]);
    expect(box().value).toBe(this.drafts[this.shown]);
    if (this.caret) expect(caret()).toEqual(this.caret);
    for (const send of Object.values(sent)) expect(send).not.toHaveBeenCalled();
    expect(new Set(stoppedIds())).toEqual(this.stopped);
    expect(new Set(cancelledIds())).toEqual(this.cancelled);
    expect(listening()).toBe(this.dictation ? 1 : 0);
  }
}

it("writes each transcript once to the draft it began in, and changes nothing else", () =>
  hegel.testAsync(async (tc) => {
    const desk = new Desk(tc);
    try {
      desk.check();
      for (const kind of tc.draw(gs.arrays(gs.sampledFrom(STEPS), { minSize: 1, maxSize: 40 }))) {
        await desk.step(kind);
        desk.check();
      }
    } finally {
      await closeDesk();
    }
  }, { testCases: 150 }), 60_000);
