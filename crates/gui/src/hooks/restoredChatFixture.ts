import { vi } from "vitest";
import { commands, type LocalChatSessionIndexEntry } from "../bindings";
import { input, load, page, session } from "../chat/chatFixture";
import { chatWorkspacePersistence } from "../chat/chatWorkspacePersistence";
import { createLocalSession } from "../chat/openChat";
import { queryClient } from "../query/queryClient";
import { useChatStore } from "../stores/chatStore";
import { initializeProjectScope } from "../stores/projectSelection";
import { useUIStore } from "../stores/uiStore";
import { toIndexEntry } from "../utils/localChatIndex";

export const scope = { connection_id: "acct-1", project_id: "ws-1" };

export function resetWorkspace() {
  queryClient.clear();
  chatWorkspacePersistence.resetForTests();
  useChatStore.setState(useChatStore.getInitialState());
  useUIStore.setState(useUIStore.getInitialState());
  initializeProjectScope(null);
}

export function mockChatStorage() {
  vi.spyOn(commands, "loadLocalChatQueues").mockResolvedValue({
    status: "ok",
    data: [],
  });
  vi.spyOn(commands, "loadChatDrafts").mockResolvedValue({
    status: "ok",
    data: [],
  });
  vi.spyOn(commands, "loadChatDraftRevisions").mockResolvedValue({
    status: "ok",
    data: {},
  });
  vi.spyOn(commands, "saveChatWorkspace").mockResolvedValue({
    status: "ok",
    data: { applied: true, revision: 1 },
  });
  vi.spyOn(commands, "flushChatPersistence").mockResolvedValue({
    status: "ok",
    data: null,
  });
}

export function indexEntry(
  id: string,
  label: string
): LocalChatSessionIndexEntry {
  return toIndexEntry({
    ...createLocalSession(label, "/repo"),
    id,
    harness: "claude",
    createdAt: "2026-12-27T05:00:00Z",
    updatedAt: "2026-12-27T05:30:00Z",
  });
}

/** Saved tabs whose chats have a provider transcript; the first is active. */
export function saveTranscriptTabs(
  ids: string[],
  { panelOpen = true, loaded = Promise.resolve() } = {}
) {
  vi.spyOn(commands, "loadLocalChatSessionIndex").mockResolvedValue({
    status: "ok",
    data: ids.map((id) => ({
      ...indexEntry(id, `Chat ${id}`),
      providerResumeId: `provider-${id}`,
      selectedSpeedTier: "default",
      messageCount: 1,
    })),
  });
  vi.spyOn(commands, "loadChatWorkspace").mockImplementation(async () => {
    await loaded;
    return {
      status: "ok",
      data: {
        order: ids.map((id) => ({
          kind: "local" as const,
          id: `pane-${id}`,
          session_id: id,
        })),
        active_id: `pane-${ids[0] ?? ""}`,
        panel_open: panelOpen,
        revision: 1,
        updated_at: "2026-12-27T06:00:00Z",
      },
    };
  });
}

export const history = (id: string) =>
  page([input(1, `history of ${id}`)], null, `revision-${id}`);

export const requestedChats = (request: ReturnType<typeof load>) =>
  request.mock.calls.map(([args]) => args.session_id);

export const shownTexts = (id: string) =>
  session(id).messages.map((row) =>
    row.kind === "user" ? row.text : row.kind
  );
