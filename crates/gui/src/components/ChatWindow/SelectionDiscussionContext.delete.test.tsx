import { required } from "../../test/required";
import { phaseOf } from "../../chat/chatSession";
import { act, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useChatStore } from "../../stores/chatStore";
import { anchorAt, ask, deleteDiscussion, discussion, emitThreadChange, PROJECT, renderChat, resetDiscussions, sessionIdOf, sessionOf, sessionsOf, settle, start, threadIds, type FakeBackend } from "./discussionDeleteFixture";

vi.mock("../../bindings", async () => (await import("../../test/discussionBindings")).discussionBindings());

let backend: FakeBackend;
beforeEach(() => { backend = resetDiscussions(); });
afterEach(() => { useChatStore.getState().reset(); });

async function clickDelete(container: HTMLElement) {
  await act(async () => { fireEvent.click(within(container).getByRole("button", { name: /^Delete discussion on/ })); await Promise.resolve(); });
  await settle();
}

it("stops a running turn before removing its session", async () => {
  renderChat(); await settle();
  const id = await start(anchorAt(0));
  await ask(backend, id);
  const session = sessionOf(id);
  const { backend: backendSessionId, turn } = phaseOf(session);
  expect(turn).toBeTruthy(); expect(backendSessionId).toBeTruthy();

  await deleteDiscussion(id);
  expect(backend.closes).toEqual([{ backendSessionId, persisted: true, midTurn: true }]);
  expect(backend.log).toEqual([`tombstone ${id}`, `close ${session.id}`, `annotations ${session.id}`]);
  expect(sessionsOf(id)).toEqual([]);
});

it("retires remotely deleted discussions and supports one-click delete from header and list", async () => {
  renderChat(); await settle();
  const kept = await start(anchorAt(0)), removed = await start(anchorAt(1)), fromList = await start(anchorAt(2));
  await ask(backend, removed);
  const sid = sessionIdOf(removed);

  backend.catalog.delete(removed);
  act(() => { emitThreadChange({ projectId: PROJECT, threadId: removed, thread: null }); });
  await settle();
  expect(threadIds()).toEqual([kept, fromList]);
  expect(sessionsOf(removed)).toEqual([]);
  expect(backend.log).toEqual([`close ${sid}`, `annotations ${sid}`]);

  act(() => { discussion().reopen(kept, { inPlace: true }); });
  await clickDelete(required(screen.getAllByTestId("selection-mini-thread")[0]));
  expect(threadIds()).toEqual([fromList]);

  const list = screen.getByRole("region", { name: "Discussions" });
  await clickDelete(list);
  expect(threadIds()).toEqual([]);
  expect(backend.catalog.size).toBe(0);
  expect(within(list).getByText("No discussions yet.")).toBeInTheDocument();
});
