import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { MemoryRouter, Route, Routes } from "react-router-dom";
import { expect, vi } from "vitest";
import { localServerRpcResult } from "../localServerClient";
import { discussionsOf } from "../pages/review/discussionSessions";
import { ReviewPage } from "../pages/review/ReviewPage";
import { reviewPath } from "../reviewRoutes";
import { useChatStore } from "../stores/chatStore";
import { initializeProjectScope } from "../stores/projectSelection";
import { useLocalChatDefaultsStore } from "../utils/localChatDefaults";
import type { Daemon, Files } from "./fakeReviews";
import { inlineDiscussionCatalog } from "./inlineDiscussionCatalog";
import { showChanges } from "./openReviewPage";
import { PaneFrame } from "./PaneFrame";
import { testProjectScope } from "./projectScope";
import { required } from "./required";
// Loaded now, so no test waits for the diff to load.
import "../components/ChatWindow/workspace/AllChangesView";

/* A review whose discussions can be asked: the test mocks
   `localServerRpcResult`, and the diff viewer with `fakeCodeView`. */

const claude = required(inlineDiscussionCatalog.providers[0]);
const catalog = {
  ...inlineDiscussionCatalog,
  providers: [
    ...inlineDiscussionCatalog.providers,
    { ...claude, id: "grok", label: "Grok", harness: "acp", custom: true, models: [{ id: "grok-1", label: "Grok" }], default_model_id: "grok-1", discovered: { ...required(inlineDiscussionCatalog.harnesses[0]), harness: "acp" } },
  ],
};
export const FILES: Files = { "a.rs": ["one", "two"], "b.rs": ["three"] };

export function open(daemon: Daemon) {
  daemon.failing.set("load_change_sides", "Not read here");
  vi.mocked(localServerRpcResult).mockImplementation((op, params = {}) => {
    const message = daemon.failing.get(op);
    const data = op === "get_supported_local_chat_harnesses" ? catalog : daemon.answer(op, params);
    return Promise.resolve(message ? { status: "error", error: { message } } : { status: "ok", data: data as never });
  });
  return render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } })}>
      <MemoryRouter initialEntries={[reviewPath("r1")]}>
        <PaneFrame>
          <Routes>
            <Route path={reviewPath(":reviewId")} element={<ReviewPage />} />
          </Routes>
        </PaneFrame>
      </MemoryRouter>
    </QueryClientProvider>
  );
}

export const reading = async () => {
  await showChanges();
  return screen.findByRole("group", { name: "Code diff selection" });
};
export const launches = (daemon: Daemon) =>
  daemon.calls("create_local_chat_session").map(([, params]) => (params as { input: Record<string, unknown> }).input);

export async function askOnFirstLine(daemon: Daemon, question: string) {
  const user = userEvent.setup();
  open(daemon);
  await reading();
  await user.keyboard("cc");
  await user.type(await screen.findByRole("textbox", { name: "New selection discussion" }), question);
  await waitFor(() => { expect(screen.getByRole("button", { name: "Ask" })).toBeEnabled(); });
  await user.keyboard("{Meta>}{Enter}{/Meta}");
  await screen.findByRole("region", { name: "Selection discussion" });
  return user;
}

export function prepare() {
  initializeProjectScope(testProjectScope);
  Element.prototype.scrollIntoView = vi.fn();
}

export function cleanUp() {
  cleanup();
  for (const { id } of discussionsOf("r1").getSnapshot().threads) discussionsOf("r1").remove(id);
  useChatStore.getState().reset();
  useLocalChatDefaultsStore.setState({ defaultProvider: null });
  vi.mocked(localServerRpcResult).mockReset();
  initializeProjectScope(null);
}
