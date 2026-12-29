import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import type { LoadLocalChatSessionReplayOutput } from "../bindings";
import { failure, load, session } from "../chat/chatFixture";
import { useChatStore } from "../stores/chatStore";
import { initializeProjectScope } from "../stores/projectSelection";
import {
  history,
  mockChatStorage,
  requestedChats,
  resetWorkspace,
  saveTranscriptTabs,
  scope,
  shownTexts,
} from "./restoredChatFixture";
import { useChatWorkspacePersistence } from "./useChatWorkspacePersistence";

type Reply =
  | { status: "ok"; data: LoadLocalChatSessionReplayOutput }
  | ReturnType<typeof failure>;

const missing: Reply = {
  status: "ok",
  data: { events: [], cache_key: null, next_cursor: null, has_more: false },
};

/** Holds every replay until the test answers it. */
function deferReplays() {
  const pending: { id: string; resolve: (reply: Reply) => void }[] = [];
  const request = load().mockImplementation(
    ({ session_id }) =>
      new Promise((resolve) => pending.push({ id: session_id, resolve }))
  );
  const answer = async (id: string, reply: Reply) => {
    const index = pending.findIndex((entry) => entry.id === id);
    if (index < 0) throw new Error(`No pending replay for ${id}`);
    await act(async () => {
      for (const entry of pending.splice(index, 1)) entry.resolve(reply);
      await Promise.resolve();
    });
  };
  return { request, answer };
}

async function restore(ids: string[], panelOpen = true) {
  saveTranscriptTabs(ids, { panelOpen });
  initializeProjectScope(scope);
  renderHook(() => {
    useChatWorkspacePersistence();
  });
  await waitFor(() => {
    expect(useChatStore.getState().paneLayout.order).toHaveLength(ids.length);
  });
}

const focus = (id: string) => {
  act(() => {
    useChatStore.getState().focusPane(`pane-${id}`);
  });
};

beforeEach(() => {
  resetWorkspace();
  mockChatStorage();
});

it("requests each chat once across rapid A, B, A switches and keeps late replies apart", async () => {
  const { request, answer } = deferReplays();
  await restore(["a", "b"]);
  await waitFor(() => {
    expect(requestedChats(request)).toEqual(["a"]);
  });
  focus("b");
  focus("a");
  focus("b");
  focus("a");
  expect(requestedChats(request)).toEqual(["a", "b"]);

  await answer("b", history("b"));
  await waitFor(() => {
    expect(shownTexts("b")).toEqual(["history of b"]);
  });
  expect(shownTexts("a")).toEqual([]);
  await answer("a", history("a"));
  await waitFor(() => {
    expect(shownTexts("a")).toEqual(["history of a"]);
  });
  expect(shownTexts("b")).toEqual(["history of b"]);

  focus("b");
  focus("a");
  expect(request).toHaveBeenCalledTimes(2);
});

it.each([
  ["the provider fails", failure("offline"), "offline"],
  ["the transcript is gone", missing, "Provider transcript was not found."],
])("keeps an error until the user retries when %s", async (_, reply, error) => {
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  const { request, answer } = deferReplays();
  await restore(["a", "b"]);
  await waitFor(() => {
    expect(request).toHaveBeenCalledTimes(1);
  });
  await answer("a", reply);
  await waitFor(() => {
    expect(session("a").providerReplay).toMatchObject({
      kind: "failed",
      error,
    });
  });

  focus("b");
  focus("a");
  expect(requestedChats(request)).toEqual(["a", "b"]);

  act(() => {
    useChatStore.getState().refreshProviderThreadSession("a");
  });
  expect(requestedChats(request)).toEqual(["a", "b", "a"]);
  await answer("a", history("a"));
  await waitFor(() => {
    expect(shownTexts("a")).toEqual(["history of a"]);
  });
  expect(session("a").providerReplay?.error).toBeNull();
});

it("waits for the panel to open before loading a transcript", async () => {
  const { request } = deferReplays();
  await restore(["a", "b"], false);
  expect(request).not.toHaveBeenCalled();
  act(() => {
    useChatStore.getState().setPanelOpen(true);
  });
  expect(requestedChats(request)).toEqual(["a"]);
});

it("does not replay a chat whose messages all arrived live", async () => {
  const { request } = deferReplays();
  await restore(["a"]);
  await waitFor(() => {
    expect(request).toHaveBeenCalledTimes(1);
  });
  act(() => {
    const store = useChatStore.getState();
    const id = store.startFreshSessionInNewTab("New Chat", "/repo");
    store.setProviderResumeId(id, "provider-new");
    store.addMessage(id, {
      kind: "user",
      text: "hello",
      timestamp: "2026-12-27T07:00:00Z",
    });
  });
  const live = useChatStore.getState().activeSessionId;
  focus("a");
  act(() => {
    if (live) useChatStore.getState().focusSession(live);
  });
  expect(requestedChats(request)).toEqual(["a"]);
});
