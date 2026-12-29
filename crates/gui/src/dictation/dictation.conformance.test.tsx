import { fireEvent, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import type { DictationFailure } from "../bindings";
import { dismissDictationProblem, useDictationStore } from "./dictation";
import {
  box, cancelledIds, closeDesk, draftOf, emit, openDesk, pressMicrophone, sent, settle, showChat, startedIds,
} from "../test/dictationDesk";
import { saveTrace, type Observation } from "../test/modelTrace";
import { required } from "../test/required";

vi.mock("../bindings", async () => (await import("../test/dictationBindings")).dictationBindings());

/**
 * Runs of the production composer in the terms of
 * verification/dictation/Dictation.tla. The test plays the service, which
 * crates/dictation/tests/conformance.rs records. The composer does not know when
 * the microphone closes, so its traces leave that out.
 */

type Draft = "d1" | "d2";
type Session = "s1" | "s2";
const SESSIONS: Session[] = ["s1", "s2"];

class Recorder {
  readonly trace: Observation[] = [];
  private selected: Draft = "d1";
  private readonly origin: Record<Session, Draft | "none"> = { s1: "none", s2: "none" };
  private readonly phase: Record<Session, string> = { s1: "new", s2: "new" };
  private readonly shown: Record<Session, number> = { s1: 0, s2: 0 };
  private readonly asked: Record<Draft, number> = { d1: 0, d2: 0 };
  private readonly sent: Record<Draft, number> = { d1: 0, d2: 0 };

  constructor() {
    openDesk({ d1: "", d2: "" });
    this.observe();
  }

  id(session: Session) { return required(startedIds()[SESSIONS.indexOf(session)]); }

  private commits(session: Session) {
    const count = (draft: Draft) => draftOf(draft).split(`${session}-words`).length - 1;
    return { d1: count("d1"), d2: count("d2") };
  }

  observe() {
    const { session: active, problem } = useDictationStore.getState();
    SESSIONS.forEach((session, index) => {
      const id = startedIds()[index];
      if (!id || ["done", "cancelled", "failed"].includes(this.phase[session])) return;
      const { d1, d2 } = this.commits(session);
      if (active?.id === id) this.phase[session] = active.phase;
      else if (d1 + d2 > 0) this.phase[session] = "done";
      else this.phase[session] = problem ? "failed" : "cancelled";
    });
    // A preview names its session, so one shown for another is noticed.
    const preview = /^(s[12])-(\d)$/.exec(active?.preview ?? "");
    if (preview) this.shown[preview[1] as Session] = Number(preview[2]);
    this.trace.push({
      state: {
        phase: { ...this.phase }, shown: { ...this.shown }, origin: { ...this.origin }, selected: this.selected,
        commits: { s1: this.commits("s1"), s2: this.commits("s2") }, asked: { ...this.asked }, sent: { ...this.sent },
      },
    });
  }

  async start(session: Session) {
    await pressMicrophone();
    expect(startedIds()).toHaveLength(SESSIONS.indexOf(session) + 1);
    this.origin[session] = this.selected;
    this.observe();
  }
  async status(session: Session, status: "recording" | "transcribing" | "cancelled") {
    await emit(this.id(session), { type: "status", status });
    this.observe();
  }
  /** The microphone button, and the service's answer. */
  async stop(session: Session, answer: "transcribing" | "cancelled" = "transcribing") {
    await pressMicrophone();
    await this.status(session, answer);
  }
  async escape(session: Session) {
    fireEvent.keyDown(box(), { key: "Escape" });
    await settle();
    expect(cancelledIds()).toContain(this.id(session));
    this.observe();
  }
  async preview(session: Session, revision: number) {
    await emit(this.id(session), { type: "partial", text: `${session}-${String(revision)}` });
    this.observe();
  }
  async final(session: Session) {
    await emit(this.id(session), { type: "final", text: `${session}-words` });
    this.observe();
  }
  async fail(session: Session, error: DictationFailure) {
    await emit(this.id(session), { type: "error", error });
    this.observe();
    dismissDictationProblem(this.origin[session]);
    await settle();
  }
  async select(draft: Draft) {
    showChat(draft);
    await settle();
    this.selected = draft;
    this.observe();
  }
  send() {
    const before = sent.onSend.mock.calls.length;
    fireEvent.keyDown(box(), { key: "Enter" });
    this.asked[this.selected] += 1;
    this.sent[this.selected] += sent.onSend.mock.calls.length - before;
    this.observe();
  }
  /** Everything the composer sent must have been asked for. */
  finish(name: string) {
    saveTrace("dictation", name, this.trace);
    const count = (numbers: Record<Draft, number>) => numbers.d1 + numbers.d2;
    expect(sent.onSend).toHaveBeenCalledTimes(count(this.asked));
    expect(sent.onStartSession).not.toHaveBeenCalled();
    expect(sent.onSteer).not.toHaveBeenCalled();
  }
}

afterEach(closeDesk);

it("records repeated results across a draft switch, and messages sent by the user", async () => {
  const run = new Recorder();
  await run.start("s1");
  await run.status("s1", "recording");
  await run.preview("s1", 1);
  await run.preview("s1", 2);
  await run.select("d2");
  await run.status("s1", "transcribing");
  await run.final("s1");
  await run.final("s1");
  await run.start("s2");
  await run.status("s2", "recording");
  await run.stop("s2");
  await run.final("s2");
  run.send();
  await run.select("d1");
  run.send();
  run.finish("composer-switch");
  expect([draftOf("d1"), draftOf("d2")]).toEqual(["s1-words", "s2-words"]);
});

it("records late results of a cancelled session during the next", async () => {
  const run = new Recorder();
  await run.start("s1");
  await run.status("s1", "recording");
  await run.stop("s1");
  await run.escape("s1");
  await run.select("d2");
  await run.start("s2");
  await run.status("s2", "recording");
  await run.preview("s1", 1);
  await run.final("s1");
  run.finish("composer-stale-session");
  expect([draftOf("d1"), draftOf("d2")]).toEqual(["", ""]);
});

it("records denied access, a retry and a stop before the recording", async () => {
  const run = new Recorder();
  await run.start("s1");
  await run.fail("s1", "microphone_denied");
  expect(screen.queryByRole("alert")).toBeNull();
  await run.start("s2");
  await run.stop("s2", "cancelled");
  await run.final("s1");
  run.finish("composer-failures");
  expect(draftOf("d1")).toBe("");
});
