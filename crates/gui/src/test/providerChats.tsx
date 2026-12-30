import { act, cleanup, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter } from "react-router-dom";
import { ChatWindow } from "../components/ChatWindow/ChatWindow";
import { shownEntry, isLocalPane } from "../chat/chatWorkspace";
import { cancelDictation, useDictationStore } from "../dictation/dictation";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import { calls } from "./providerBindings";

/** The complete chat window for each kind of provider, down to the desktop commands. */

export const PROVIDERS = {
  claude: { harness: "claude" },
  codex: { harness: "codex" },
  acp: { harness: "acp", providerId: "local:acp:writer" },
} as const satisfies Record<string, Partial<ChatSession>>;
export type Provider = keyof typeof PROVIDERS;
export const PROVIDER_NAMES = Object.keys(PROVIDERS) as Provider[];

/** A chat that was never sent to its provider, and one whose session is live. */
const newChat = (provider: Provider): ChatSession => ({
  id: "new", label: "New", messages: [], status: "open", backendSessionId: null, providerResumeId: null,
  projectPath: "/test/project", ...PROVIDERS[provider],
});
const liveChat = (provider: Provider): ChatSession => ({
  ...newChat(provider), id: "live", label: "Live", backendSessionId: "backend-live", providerResumeId: "resume-live",
  lifecycle: "idle", phase: { kind: "idle", backend: "backend-live", turn: null, compacting: false, summary: null },
  messages: [{ kind: "user", text: "Earlier", timestamp: "2026-01-01T00:00:00Z" }],
});

function Shown() {
  const shown = useChatStore((state) => shownEntry(state.paneLayout));
  const focus = useChatStore((state) => state.composerFocusRevision > state.composerFocusHandledRevision ? state.composerFocusRevision : null);
  return isLocalPane(shown) ? <ChatWindow key={shown.sessionId} sessionId={shown.sessionId} composerFocusRevision={focus} /> : null;
}

export async function showProviderChat(id: "new" | "live") {
  act(() => { useChatStore.getState().focusSession(id); });
  await screen.findByRole("button", { name: "Dictate" });
}

export async function openProviderChats(provider: Provider, drafts: { new: string; live: string }, ui: ReactNode = <Shown />) {
  localStorage.clear();
  useChatStore.setState({
    ...useChatStore.getInitialState(),
    sessions: { new: newChat(provider), live: liveChat(provider) },
    panelOpen: true,
  });
  for (const [id, text] of Object.entries(drafts)) useUIStore.getState().setDraft(id, text);
  render(ui, { wrapper: MemoryRouter });
  await showProviderChat("live");
  await showProviderChat("new");
}

export async function closeProviderChats() {
  const { session } = useDictationStore.getState();
  if (session) cancelDictation(session.draftId);
  cleanup();
  await act(async () => { await new Promise((resolve) => setTimeout(resolve)); });
  useDictationStore.setState(useDictationStore.getInitialState(), true);
  useUIStore.setState(useUIStore.getInitialState(), true);
  useChatStore.setState(useChatStore.getInitialState(), true);
  calls.length = 0;
}
