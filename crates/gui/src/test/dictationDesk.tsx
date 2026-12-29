import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { vi } from "vitest";
import { commands, type DictationEvent, type DictationUpdate } from "../bindings";
import { ChatComposer } from "../components/ChatWindow/ChatComposer";
import { shownEntry } from "../chat/chatWorkspace";
import { cancelDictation, useDictationStore } from "../dictation/dictation";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import type { TextRange } from "../dictation/draftEdit";
import { listeners } from "./dictationBindings";
import { required } from "./required";

/** Message boxes of several chats, with a dictation service driven by hand. */

export const sent = { onSend: vi.fn(), onStartSession: vi.fn(), onSteer: vi.fn() };

export const listening = () => listeners.size;
const ids = (command: "startDictation" | "stopDictation" | "cancelDictation" | "dictationVoice") =>
  vi.mocked(commands[command]).mock.calls.map(([id]) => id);
export const startedIds = () => ids("startDictation");
export const stoppedIds = () => ids("stopDictation");
export const cancelledIds = () => ids("cancelDictation");
/** The session of each request for a picture of the voice. */
export const voiceIds = () => ids("dictationVoice");
export const lastStarted = () => required(startedIds().at(-1));

export async function settle() {
  await act(async () => { for (let i = 0; i < 20; i++) await Promise.resolve(); });
}

export async function emit(session_id: string, update: DictationUpdate) {
  const payload: DictationEvent = { session_id, update };
  act(() => { for (const listener of [...listeners]) listener({ event: "dictation-event", id: 1, payload }); });
  await settle();
}

const chat = (id: string): ChatSession => ({
  id, label: id, messages: [], status: "open", harness: "claude", backendSessionId: null, providerResumeId: null,
});

function Composer({ chatId }: { chatId: string }) {
  const draft = useUIStore((state) => state.chatViews.drafts[chatId] ?? "");
  return (
    <ChatComposer
      session={chat(chatId)}
      inputValue={draft}
      setInputValue={(text) => { useUIStore.getState().setDraft(chatId, text); }}
      inputRef={inputRef}
      harnessCatalog={null}
      visibleHarness={null}
      providerOptions={[]}
      selectedProviderId=""
      supportedModelIds={new Set()}
      supportedReasoningEffortIds={new Set()}
      speedTiers={[]}
      supportedSpeedTierIds={new Set()}
      isBusy={false}
      isActive
      lockedHarness={false}
      hasResume={false}
      hasAvailableHarness
      canUseComposer
      canSendMessage
      shouldStartOrResume={false}
      submitLabel="Send message"
      composerPlaceholder="Message"
      ctxPct={0}
      ctxColor=""
      usage={null}
      onHarnessChange={vi.fn()}
      onModelChange={vi.fn()}
      onReasoningEffortChange={vi.fn()}
      onSpeedTierChange={vi.fn()}
      onPermissionModeChange={vi.fn()}
      {...sent}
    />
  );
}
const inputRef: { current: HTMLTextAreaElement | null } = { current: null };

function Desk() {
  const shown = useChatStore((state) => shownEntry(state.paneLayout));
  const chatId = shown && shown.kind !== "run" ? shown.sessionId : null;
  return chatId ? <Composer key={chatId} chatId={chatId} /> : null;
}

export function openDesk(drafts: Record<string, string>) {
  const chats = Object.keys(drafts);
  useChatStore.setState({
    ...useChatStore.getInitialState(),
    sessions: Object.fromEntries(chats.map((id) => [id, chat(id)])),
    panelOpen: true,
  });
  for (const [id, text] of Object.entries(drafts)) useUIStore.getState().setDraft(id, text);
  for (const id of chats) showChat(id);
  showChat(required(chats[0]));
  return render(<Desk />);
}

/** Ends what is left over and waits for its last requests, so nothing reaches the next test. */
export async function closeDesk() {
  cleanup();
  const { session } = useDictationStore.getState();
  if (session) cancelDictation(session.draftId);
  await settle();
  useDictationStore.setState(useDictationStore.getInitialState(), true);
  useUIStore.setState(useUIStore.getInitialState(), true);
  vi.clearAllMocks();
}

export const showChat = (id: string) => { act(() => { useChatStore.getState().focusSession(id); }); };
export const closeTab = (id: string) => {
  const { paneLayout, closePane } = useChatStore.getState();
  const pane = paneLayout.order.find((entry) => entry.kind !== "run" && entry.sessionId === id);
  act(() => { closePane(required(pane).id); });
};

export const draftOf = (id: string) => useUIStore.getState().chatViews.drafts[id] ?? "";
export const box = () => screen.getByTestId<HTMLTextAreaElement>("local-chat-composer");
export const microphone = () => screen.getByRole("button", { name: "Dictate" });
export const caret = (): TextRange => ({ start: box().selectionStart, end: box().selectionEnd });

export async function pressMicrophone() {
  fireEvent.click(microphone());
  await settle();
}

export function select({ start, end }: TextRange) {
  act(() => { box().focus(); });
  box().setSelectionRange(start, end);
}

/** Replaces the selection, as typing and pasting do. */
export function type(text: string) {
  const element = box();
  act(() => { element.focus(); });
  const { start, end } = caret();
  fireEvent(element, new InputEvent("beforeinput", { bubbles: true }));
  const value = element.value.slice(0, start) + text + element.value.slice(end);
  const at = start + text.length;
  fireEvent.input(element, { target: { value, selectionStart: at, selectionEnd: at } });
  element.setSelectionRange(at, at);
}
