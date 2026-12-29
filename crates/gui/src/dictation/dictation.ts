import { flushSync } from "react-dom";
import { create } from "zustand";
import { commands, events, type DictationEvent, type DictationFailure } from "../bindings";
import { findEntry } from "../chat/chatWorkspace";
import { useChatStore } from "../stores/chatStore";
import {
  applyEdit,
  editBetween,
  followEdit,
  selectionAfterInsert,
  transcriptEdit,
  type EditHint,
  type TextRange,
} from "./draftEdit";
import type { Draft } from "./drafts";

export type DictationPhase = "starting" | "recording" | "transcribing";

/** When the microphone opened and closed, in milliseconds since 1970. */
export interface Recorded { from: number | null; until: number | null }

/** Why a dictation added nothing. The user can try again after any of them. */
export type DictationProblem = DictationFailure | "busy" | "unavailable" | "no_speech";

interface DictationState {
  /** The one dictation in progress, and the draft it belongs to. */
  session: { id: string; draftId: string; phase: DictationPhase; preview: string; recorded: Recorded } | null;
  problem: { draftId: string; reason: DictationProblem } | null;
}

/** An editor on screen. */
export interface DraftField {
  draftId: string;
  element: HTMLTextAreaElement;
  /** Focus that would be lost, or is on a control in here, returns to the text with the transcript. */
  region: Element | null;
  /** Where a transcript goes if dictation starts now. */
  selection: () => TextRange;
  /** Whether an input method is composing, which a new value would break. */
  composing: () => boolean;
}

interface Session {
  id: string;
  draft: Draft;
  /** The draft as last seen, and where in it the transcript goes. */
  text: string;
  range: TextRange;
  /** Held while an input method is composing. */
  transcript: string | null;
  /** Settles once the start request was answered or given up. */
  opened: Promise<void>;
  stopping: boolean;
  cleanups: (() => void)[];
}

const IDLE: DictationState = { session: null, problem: null };

/** Never holds audio. Do not log its preview. */
export const useDictationStore = create<DictationState>(() => IDLE);

let active: Session | null = null;
/** The editors on screen, the latest last. Two can show the same draft. */
let fields: readonly DraftField[] = [];
/** The last cancellation. The microphone is free once it settles. */
let released: Promise<void> = Promise.resolve();

function fieldOf(draftId: string) {
  const shown = fields.filter((field) => field.draftId === draftId);
  return shown.find(({ element }) => element === document.activeElement) ?? shown.at(-1) ?? null;
}

function end(session: Session, reason?: DictationProblem) {
  if (active !== session) return;
  active = null;
  for (const cleanup of session.cleanups.splice(0)) cleanup();
  useDictationStore.setState({ session: null, problem: reason ? { draftId: session.draft.id, reason } : null });
}

/**
 * Starts dictating into a draft at the selection of its editor. Returns the
 * session's ID, or null if another one is in progress.
 */
export function startDictation(draft: Draft): string | null {
  if (active) {
    if (active.draft.id !== draft.id) useDictationStore.setState({ problem: { draftId: draft.id, reason: "busy" } });
    return null;
  }

  const id = crypto.randomUUID();
  const text = draft.read() ?? "";
  const range = fieldOf(draft.id)?.selection() ?? { start: text.length, end: text.length };
  const session: Session = {
    id, draft, text, range, transcript: null, opened: Promise.resolve(), stopping: false,
    cleanups: [draft.subscribe(() => { followStored(session); })],
  };
  if (draft.chatId !== null) session.cleanups.push(cancelWhenClosed(draft.chatId, draft.id));
  active = session;
  useDictationStore.setState({ session: { id, draftId: draft.id, phase: "starting", preview: "", recorded: { from: null, until: null } }, problem: null });
  session.opened = open(session);
  return id;
}

async function open(session: Session) {
  try {
    await released;
    const unlisten = await events.dictationEvent.listen(({ payload }) => { receive(session, payload); });
    if (active !== session) {
      unlisten();
      return;
    }
    session.cleanups.push(unlisten);
    const started = await commands.startDictation(session.id);
    if (started.status === "error") end(session, started.error === "busy" ? "busy" : "unavailable");
  } catch (error) {
    console.warn("Dictation could not start", error);
    end(session, "unavailable");
  }
}

/** Closing a tab or deleting its chat discards the dictation; switching does not. */
function cancelWhenClosed(chatId: string, draftId: string) {
  const tab = findEntry(useChatStore.getState().paneLayout, { sessionId: chatId })?.id;
  return useChatStore.subscribe(({ sessions, paneLayout }) => {
    const open = chatId in sessions && (!tab || paneLayout.order.some((pane) => pane.id === tab));
    if (!open) cancelDictation(draftId);
  });
}

function receive(session: Session, { session_id, update }: DictationEvent) {
  if (active !== session || session_id !== session.id) return;
  switch (update.type) {
    case "status":
      if (update.status === "cancelled") {
        end(session);
      } else {
        const phase = update.status;
        show(({ recorded }) => ({ phase, recorded: timed(recorded, phase) }));
      }
      return;
    case "partial":
      show(() => ({ preview: update.text }));
      return;
    case "final":
      session.transcript = update.text;
      insertTranscript();
      return;
    case "error":
      end(session, update.error);
  }
}

type Shown = NonNullable<DictationState["session"]>;

function show(change: (session: Shown) => Partial<Shown>) {
  useDictationStore.setState(({ session }) => ({ session: session && { ...session, ...change(session) } }));
}

function timed({ from, until }: Recorded, phase: DictationPhase): Recorded {
  if (phase === "recording") return { from: from ?? Date.now(), until };
  return { from, until: from === null ? null : until ?? Date.now() };
}

/** Keeps the place of the transcript while its draft is edited. */
export function followDraft(draftId: string, text: string, hint?: EditHint) {
  if (active?.draft.id !== draftId || active.text === text) return;
  active.range = followEdit(active.range, editBetween(active.text, text, hint));
  active.text = text;
}

function followStored({ draft }: Session) {
  const text = draft.read();
  if (text === null) cancelDictation(draft.id);
  else followDraft(draft.id, text);
}

/** Writes the finished transcript to its draft, once, unless an input method is composing. */
export function insertTranscript() {
  const session = active;
  if (session?.transcript == null) return;
  const { draft, text, range, transcript } = session;
  const target = fieldOf(draft.id);
  if (target?.composing()) return;

  const edit = transcriptEdit(text, range, transcript);
  end(session, edit ? undefined : "no_speech");
  if (!edit) return;

  const write = () => { draft.write(applyEdit(text, edit)); };
  if (!target) {
    write();
    return;
  }
  // A new value moves the caret to the end, so put it back.
  const { element } = target;
  const { selectionStart: start, selectionEnd, selectionDirection } = element;
  const selection = selectionAfterInsert({ start, end: selectionEnd }, edit);
  // The controls that may have focus go away with the write.
  const returns = losesFocus(target);
  flushSync(write);
  if (returns) element.focus({ preventScroll: true });
  element.setSelectionRange(selection.start, selection.end, selectionDirection);
}

function losesFocus({ region }: DraftField) {
  const { activeElement } = document;
  return region !== null && (!activeElement || activeElement === document.body || region.contains(activeElement));
}

/** Ends the recording. The transcript follows. */
export async function stopDictation(id: string) {
  const session = active;
  if (session?.id !== id || session.stopping) return;
  session.stopping = true;
  // The start must arrive first, or the stop would find nothing to stop.
  await session.opened;
  if (await reached("stop", () => commands.stopDictation(id))) return;
  if (active !== session) return;
  end(session, "unavailable");
  release(session);
}

/** Discards the dictation into a draft, if there is one. The draft stays as it is. */
export function cancelDictation(draftId: string) {
  const session = active;
  if (session?.draft.id !== draftId) return;
  end(session);
  release(session);
}

function release(session: Session) {
  released = session.opened.then(async () => {
    await reached("cancel", () => commands.cancelDictation(session.id));
  });
}

async function reached(name: string, request: () => ReturnType<typeof commands.stopDictation>): Promise<boolean> {
  try {
    const result = await request();
    if (result.status === "ok") return true;
    console.warn(`Dictation did not ${name}`, result.error);
  } catch (error) {
    console.warn(`Dictation did not ${name}`, error);
  }
  return false;
}

export function dismissDictationProblem(draftId: string) {
  useDictationStore.setState(({ problem }) => ({ problem: problem?.draftId === draftId ? null : problem }));
}

/**
 * Connects an editor on screen. When the last one of a draft goes away, a
 * recording stops, so the microphone is never open out of sight; the transcript
 * still reaches the draft it was started from.
 */
export function attachDraftField(attached: DraftField): () => void {
  fields = [...fields, attached];
  return () => {
    fields = fields.filter((field) => field !== attached);
    // The editor may be on its way to another place on the page.
    queueMicrotask(() => { leave(attached.draftId); });
  };
}

function leave(draftId: string) {
  if (active?.draft.id !== draftId || fieldOf(draftId)) return;
  if (active.transcript !== null) insertTranscript();
  else if (useDictationStore.getState().session?.phase !== "transcribing") void stopDictation(active.id);
}

const endsHold = ({ key, code }: KeyboardEvent) =>
  key === "Control" || key === "Shift" || code === "KeyD" || key.toLowerCase() === "d";

/**
 * Dictates into a draft until the shortcut is released. Its editor may still be
 * opening, so the release is heard here.
 */
export function holdDictation(draft: Draft) {
  const id = startDictation(draft);
  if (!id) return;
  const held = new AbortController();
  const release = () => {
    held.abort();
    void stopDictation(id);
  };
  window.addEventListener("keyup", (up) => { if (endsHold(up)) release(); }, { capture: true, signal: held.signal });
  window.addEventListener("blur", release, { signal: held.signal });
}
