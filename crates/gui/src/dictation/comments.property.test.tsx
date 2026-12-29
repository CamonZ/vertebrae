import { act, fireEvent, screen, within } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";
import { acted, closeEditors, draftNamed, editor, NAMES, showEditors, shownEditors, type Name } from "../test/commentDesk";
import { cancelledIds, emit, lastStarted, listening, settle, startedIds, stoppedIds } from "../test/dictationDesk";
import { drawRange, expectTranscript, TRANSCRIPTS, WORDS } from "../test/draftOracle";

vi.mock("../bindings", async () => (await import("../test/dictationBindings")).dictationBindings());

const chord = { key: "D", code: "KeyD", ctrlKey: true, shiftKey: true };
const STEPS = [
  "type", "type", "type", "press", "press", "press", "repeat", "release", "release", "release", "button",
  "recording", "recording", "recording", "final", "final", "final", "partial", "stale", "fail", "escape",
  "open", "open", "open", "close", "submit",
] as const;

/** The draft as the pieces around the captured selection, which edits splice. */
interface Dictation { id: string; name: Name; left: string; selected: string; right: string; recording: boolean; stopped: boolean }

/** Editors of one chat as the test understands them. */
class Model {
  readonly drafts: Record<Name, string> = { one: "", two: "", three: "" };
  dictation: Dictation | null = null;
  held = false;
  readonly submitted: [Name, string][] = [];
  readonly ended: string[] = [];
  readonly stopped: string[] = [];
  readonly cancelled: string[] = [];

  constructor(private readonly tc: TestCase) { showEditors(["one"]); }

  /** Often where the dictation is, as that is where something can go wrong. */
  private name() {
    const { dictation } = this;
    return this.tc.draw(gs.sampledFrom(dictation ? [...NAMES, dictation.name, dictation.name, dictation.name] : [...NAMES]));
  }
  private shown(name: Name) { return shownEditors().includes(name); }

  private end() {
    if (this.dictation) this.ended.push(this.dictation.id);
    this.dictation = null;
    // The keys only end the dictation they began.
    this.held = false;
  }
  private cancel() {
    if (this.dictation) this.cancelled.push(this.dictation.id);
    this.end();
  }
  private stop() {
    const { dictation } = this;
    if (!dictation || dictation.stopped) return;
    dictation.stopped = true;
    this.stopped.push(dictation.id);
  }

  private type(name: Name) {
    const element = editor(name);
    const before = this.drafts[name];
    const { start, end } = drawRange(this.tc, before);
    const typed = this.tc.draw(gs.sampledFrom([...WORDS, ""]));
    act(() => { element.focus(); });
    element.setSelectionRange(start, end);
    fireEvent(element, new InputEvent("beforeinput", { bubbles: true }));
    const at = start + typed.length;
    fireEvent.input(element, { target: { value: before.slice(0, start) + typed + before.slice(end), selectionStart: at, selectionEnd: at } });
    element.setSelectionRange(at, at);
    this.splice(name, start, end, typed);
  }

  private splice(name: Name, start: number, end: number, typed: string) {
    const before = this.drafts[name];
    const after = before.slice(0, start) + typed + before.slice(end);
    this.drafts[name] = after;
    const { dictation } = this;
    if (dictation?.name !== name || after === before) return;
    const { left, selected, right } = dictation;
    const last = left.length + selected.length;
    if (end <= left.length) dictation.left = left.slice(0, start) + typed + left.slice(end);
    else if (start >= last) dictation.right = right.slice(0, start - last) + typed + right.slice(end - last);
    else Object.assign(dictation, { left: before.slice(0, start) + typed, selected: "", right: before.slice(end) });
  }

  private begin(name: Name, act: () => void) {
    const { selectionStart: start, selectionEnd: end } = editor(name);
    act();
    if (this.dictation) return false;
    const text = this.drafts[name];
    this.dictation = {
      id: "", name, left: text.slice(0, start), selected: text.slice(start, end), right: text.slice(end), recording: false, stopped: false,
    };
    return true;
  }

  private press(name: Name) {
    act(() => { editor(name).focus(); });
    if (this.begin(name, () => { expect(fireEvent.keyDown(editor(name), chord)).toBe(false); })) this.held = true;
  }

  private button(name: Name) {
    act(() => { editor(name).focus(); });
    const own = this.dictation?.name === name;
    this.begin(name, () => { fireEvent.click(within(screen.getByRole("region", { name })).getByRole("button", { name: "Dictate comment" })); });
    if (own) this.stop();
  }

  private release() {
    fireEvent.keyUp(document.activeElement ?? document.body, { key: "Control" });
    if (this.held) this.stop();
    this.held = false;
  }

  private async record() {
    const { dictation } = this;
    if (!dictation || dictation.recording || dictation.stopped) return;
    dictation.recording = true;
    await emit(dictation.id, { type: "status", status: "recording" });
  }

  private async final() {
    const { dictation } = this;
    if (!dictation?.recording || !dictation.stopped) return;
    const transcript = this.tc.draw(gs.sampledFrom(TRANSCRIPTS));
    await emit(dictation.id, { type: "status", status: "transcribing" });
    await emit(dictation.id, { type: "final", text: transcript });
    this.end();
    if (!transcript.trim()) return;
    const { name, left, right } = dictation;
    this.drafts[name] = left + expectTranscript(draftNamed(name).read() ?? "", { left, right, transcript }) + right;
  }

  private async stale() {
    const id = this.ended.length ? this.tc.draw(gs.sampledFrom(this.ended)) : "unknown";
    await emit(id, { type: "partial", text: "STALE" });
    await emit(id, { type: "final", text: "STALE" });
    await emit(id, { type: "error", error: "recognizer_failed" });
  }

  private escape() {
    const before = shownEditors();
    const name = before.find((shown) => document.activeElement === editor(shown));
    if (!name) return;
    const cancels = this.dictation !== null && this.shown(this.dictation.name);
    fireEvent.keyDown(editor(name), { key: "Escape" });
    if (cancels) {
      this.cancel();
      expect(shownEditors()).toEqual(before);
    } else expect(shownEditors()).toEqual(before.filter((shown) => shown !== name));
  }

  private close(name: Name) {
    fireEvent.click(within(screen.getByRole("region", { name })).getByRole("button", { name: "Cancel" }));
    if (this.dictation?.name === name) this.stop();
  }

  private submit(name: Name) {
    const body = this.drafts[name];
    fireEvent.keyDown(editor(name), { key: "Enter", metaKey: true });
    if (!body.trim()) return;
    if (this.dictation?.name === name) this.cancel();
    this.submitted.push([name, body]);
    this.drafts[name] = "";
  }

  private readonly inEditor: Partial<Record<(typeof STEPS)[number], (name: Name) => void>> = {
    type: (name) => { this.type(name); },
    press: (name) => { this.press(name); },
    repeat: (name) => { fireEvent.keyDown(editor(name), { ...chord, repeat: true }); },
    button: (name) => { this.button(name); },
    close: (name) => { this.close(name); },
    submit: (name) => { this.submit(name); },
  };
  private readonly anywhere: Partial<Record<(typeof STEPS)[number], (name: Name) => void | Promise<void>>> = {
    release: () => { this.release(); },
    recording: () => this.record(),
    final: () => this.final(),
    partial: async () => { if (this.dictation) await emit(this.dictation.id, { type: "partial", text: "PREVIEW" }); },
    stale: () => this.stale(),
    fail: async () => { if (this.dictation) await emit(this.dictation.id, { type: "error", error: "microphone_lost" }); this.end(); },
    escape: () => { this.escape(); },
    open: (name) => { if (!this.shown(name)) showEditors([...shownEditors(), name]); },
  };

  async step(kind: (typeof STEPS)[number]) {
    const name = this.name();
    if (this.shown(name)) this.inEditor[kind]?.(name);
    await this.anywhere[kind]?.(name);
    await settle();
    if (this.dictation?.id === "") this.dictation.id = lastStarted();
    await this.answerEarlyStop();
  }

  /** The service cancels what was stopped before it recorded. */
  private async answerEarlyStop() {
    const { dictation } = this;
    if (!dictation?.stopped || dictation.recording) return;
    await emit(dictation.id, { type: "status", status: "cancelled" });
    this.end();
  }

  check() {
    for (const name of NAMES) expect(draftNamed(name).read()).toBe(this.drafts[name]);
    for (const name of shownEditors()) expect(editor(name).value).toBe(this.drafts[name]);
    expect(startedIds()).toEqual([...this.ended, ...(this.dictation ? [this.dictation.id] : [])]);
    expect(stoppedIds()).toEqual(this.stopped);
    expect(cancelledIds()).toEqual(this.cancelled);
    expect(listening()).toBe(this.dictation ? 1 : 0);
    expect(acted.submit.mock.calls).toEqual(this.submitted);
    expect(acted.sendToMain).not.toHaveBeenCalled();
    expect(acted.edit).not.toHaveBeenCalled();
  }
}

it("writes each transcript once to the comment it began in, and submits nothing by itself", () =>
  hegel.testAsync(async (tc) => {
    const model = new Model(tc);
    try {
      for (const kind of tc.draw(gs.arrays(gs.sampledFrom(STEPS), { minSize: 20, maxSize: 60 }))) {
        await model.step(kind);
        model.check();
      }
    } finally {
      await closeEditors();
    }
  }, { testCases: 150 }), 60_000);
