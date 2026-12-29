import { flushSync } from "react-dom";
import { create } from "zustand";
import { commands, events, type DictationEvent, type DictationFailure } from "../bindings";
import { findEntry } from "../chat/chatWorkspace";
import { useChatStore } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import {
  applyEdit,
  editBetween,
  followEdit,
  selectionAfterInsert,
  transcriptEdit,
  type EditHint,
  type TextRange,
} from "./draftEdit";

export type DictationPhase = "starting" | "recording" | "transcribing";

/** When the microphone opened and closed, in milliseconds since 1970. */
export interface Recorded { from: number | null; until: number | null }

/** Why a dictation added nothing. The user can try again after any of them. */
export type DictationProblem = DictationFailure | "busy" | "unavailable" | "no_speech";

interface DictationState {
  /** The one dictation in progress, and the chat whose draft it belongs to. */
  session: { id: string; chatId: string; phase: DictationPhase; preview: string; recorded: Recorded } | null;
  problem: { chatId: string; reason: DictationProblem } | null;
}

/** The message box on screen. */
export interface DraftField {
  chatId: string;
  element: HTMLTextAreaElement;
  /** Where a transcript goes if dictation starts now. */
  selection: () => TextRange;
  /** Whether an input method is composing, which a new value would break. */
  composing: () => boolean;
}

interface Session {
  id: string;
  chatId: string;
  /** The draft as last seen, and where in it the transcript goes. */
  draft: string;
  range: TextRange;
  /** Held while an input method is composing. */
  transcript: string | null;
  /** Settles once the start request was answered or given up. */
  opened: Promise<void>;
  cleanups: (() => void)[];
}

const IDLE: DictationState = { session: null, problem: null };

/** Never holds audio. Do not log its preview. */
export const useDictationStore = create<DictationState>(() => IDLE);

let active: Session | null = null;
let field: DraftField | null = null;
/** The last cancellation. The microphone is free once it settles. */
let released: Promise<void> = Promise.resolve();

const draftOf = (chatId: string) => useUIStore.getState().chatViews.drafts[chatId] ?? "";
const fieldOf = (chatId: string) => (field?.chatId === chatId ? field : null);

function end(session: Session, reason?: DictationProblem) {
  if (active !== session) return;
  active = null;
  for (const cleanup of session.cleanups.splice(0)) cleanup();
  useDictationStore.setState({ session: null, problem: reason ? { chatId: session.chatId, reason } : null });
}

/**
 * Starts dictating into a chat's draft at its selection. Returns the session's
 * ID, or null if another one is in progress.
 */
export function startDictation(chatId: string): string | null {
  if (active) {
    if (active.chatId !== chatId) useDictationStore.setState({ problem: { chatId, reason: "busy" } });
    return null;
  }

  const id = crypto.randomUUID();
  const draft = draftOf(chatId);
  const range = fieldOf(chatId)?.selection() ?? { start: draft.length, end: draft.length };
  const session: Session = {
    id, chatId, draft, range, transcript: null, opened: Promise.resolve(),
    cleanups: [
      useUIStore.subscribe(() => { followDraft(chatId, draftOf(chatId)); }),
      cancelWhenClosed(chatId),
    ],
  };
  active = session;
  useDictationStore.setState({ session: { id, chatId, phase: "starting", preview: "", recorded: { from: null, until: null } }, problem: null });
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
function cancelWhenClosed(chatId: string) {
  const tab = findEntry(useChatStore.getState().paneLayout, { sessionId: chatId })?.id;
  return useChatStore.subscribe(({ sessions, paneLayout }) => {
    const open = chatId in sessions && (!tab || paneLayout.order.some((pane) => pane.id === tab));
    if (!open) cancelDictation(chatId);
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
export function followDraft(chatId: string, draft: string, hint?: EditHint) {
  if (active?.chatId !== chatId || active.draft === draft) return;
  active.range = followEdit(active.range, editBetween(active.draft, draft, hint));
  active.draft = draft;
}

/** Writes the finished transcript to its draft, once, unless an input method is composing. */
export function insertTranscript() {
  const session = active;
  if (session?.transcript == null) return;
  const { chatId, draft, range, transcript } = session;
  const target = fieldOf(chatId);
  if (target?.composing()) return;

  const edit = transcriptEdit(draft, range, transcript);
  end(session, edit ? undefined : "no_speech");
  if (!edit) return;

  const write = () => { useUIStore.getState().setDraft(chatId, applyEdit(draft, edit)); };
  if (!target) {
    write();
    return;
  }
  // A new value moves the caret to the end, so put it back.
  const { element } = target;
  const { selectionStart: start, selectionEnd, selectionDirection } = element;
  const selection = selectionAfterInsert({ start, end: selectionEnd }, edit);
  flushSync(write);
  element.setSelectionRange(selection.start, selection.end, selectionDirection);
}

/** Ends the recording. The transcript follows. */
export async function stopDictation(id: string) {
  const session = active;
  if (session?.id !== id) return;
  // The start must arrive first, or the stop would find nothing to stop.
  await session.opened;
  if (await reached("stop", () => commands.stopDictation(id))) return;
  if (active !== session) return;
  end(session, "unavailable");
  release(session);
}

/** Discards the dictation of a chat, if it has one. Its draft stays as it is. */
export function cancelDictation(chatId: string) {
  const session = active;
  if (session?.chatId !== chatId) return;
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

export function dismissDictationProblem(chatId: string) {
  useDictationStore.setState(({ problem }) => ({ problem: problem?.chatId === chatId ? null : problem }));
}

/**
 * Connects the message box on screen. When it goes away, a recording stops, so
 * the microphone is never open out of sight; the transcript still reaches the
 * draft it was started from.
 */
export function attachDraftField(attached: DraftField): () => void {
  field = attached;
  return () => {
    if (field === attached) field = null;
    if (active?.chatId !== attached.chatId) return;
    if (active.transcript !== null) insertTranscript();
    else if (useDictationStore.getState().session?.phase !== "transcribing") void stopDictation(active.id);
  };
}
