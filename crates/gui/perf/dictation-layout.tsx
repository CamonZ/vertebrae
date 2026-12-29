// The complete chat panel with a dictation service and a clock driven by
// dictation-layout.mjs. `?width=320&draft=…&theme=light` set it up.
import { QueryClientProvider } from "@tanstack/react-query";
import { emit } from "@tauri-apps/api/event";
import { mockIPC } from "@tauri-apps/api/mocks";
import { createRoot } from "react-dom/client";
import { MemoryRouter } from "react-router-dom";
import type { DictationUpdate } from "../src/bindings";
import { ChatWindowManager } from "../src/components/ChatWindow/ChatWindowManager";
import { VOICES } from "../src/dictation/aurora/preview/script";
import { WIDTH_STORAGE_KEY } from "../src/hooks/useChatPanelLayout";
import { useTheme } from "../src/hooks/useTheme";
import { queryClient } from "../src/query/queryClient";
import { useChatStore } from "../src/stores/chatStore";
import { usePreferencesStore } from "../src/stores/preferencesStore";
import { initializeProjectScope } from "../src/stores/projectSelection";
import { useUIStore } from "../src/stores/uiStore";
import { chatCatalogWithAgents } from "../src/test/localChatCatalog";
import "../src/index.css";

const params = new URLSearchParams(location.search);
localStorage.clear();
localStorage.setItem(WIDTH_STORAGE_KEY, params.get("width") ?? "320");
usePreferencesStore.setState({ theme: params.get("theme") === "light" ? "light" : "dark" });

let now = Date.now();
Date.now = () => now;

const commands: string[] = [];
let session = "";
let heard = 0;
const answers: Record<string, unknown> = {
  get_projects: [],
  get_current_project_path: "/repo",
  get_current_project: "/repo",
  get_local_file_roots: ["/repo"],
  get_supported_local_chat_harnesses: chatCatalogWithAgents(),
  load_local_chat_project_history: { sessions: [], excludedIds: [] },
  discover_local_chat_child_sessions: [],
  load_local_chat_annotations: [],
};
mockIPC((command, args) => {
  commands.push(command);
  if (command === "start_dictation") {
    session = (args as { sessionId: string }).sessionId;
    heard = 0;
  }
  if (command === "dictation_voice") return VOICES.speech[heard++ % VOICES.speech.length];
  return answers[command] ?? null;
}, { shouldMockEvents: true });

const id = "chat";
initializeProjectScope({ connection_id: "local", project_id: "fixture" });
useChatStore.setState({
  sessions: {
    [id]: {
      id, label: "Dictation", title: "Dictation", messages: [], status: "open", harness: "claude",
      backendSessionId: null, providerResumeId: null, projectPath: "/repo", permissionMode: "acceptEdits",
    },
  },
  activeSessionId: id,
  paneLayout: { order: [{ id: "pane", sessionId: id }], activeId: "pane" },
  panelOpen: true,
});
useUIStore.getState().setDraft(id, params.get("draft") ?? "");

const fixture = {
  commands,
  emit: (update: DictationUpdate) => emit("dictation-event", { session_id: session, update }),
  pass: (seconds: number) => { now += seconds * 1000; },
  draft: () => useUIStore.getState().chatViews.drafts[id] ?? "",
};
Object.assign(window, { fixture });

function Panel() {
  useTheme();
  return <ChatWindowManager />;
}

createRoot(document.getElementById("root")!).render(
  <QueryClientProvider client={queryClient}><MemoryRouter><Panel /></MemoryRouter></QueryClientProvider>
);
