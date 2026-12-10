import { act, fireEvent, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useChatStore } from "../../stores/chatStore";
import {
  anchorAt,
  PROJECT,
  ask,
  deleteDiscussion,
  discussion,
  emitThreadChange,
  renderChat,
  resetDiscussions,
  sessionIdOf,
  sessionOf,
  sessionsOf,
  settle,
  start,
  threadIds,
  type FakeBackend,
} from "./discussionDeleteFixture";

vi.mock("../../bindings", async () =>
  (await import("../../test/discussionBindings")).discussionBindings()
);

let backend: FakeBackend;

beforeEach(() => {
  backend = resetDiscussions();
});

afterEach(() => {
  useChatStore.getState().reset();
});

async function clickDelete(container: HTMLElement) {
  await act(async () => {
    fireEvent.click(
      within(container).getByRole("button", { name: /^Delete discussion on/ })
    );
    await Promise.resolve();
  });
  await settle();
}

it("stops a running turn's process before removing its session", async () => {
  renderChat();
  await settle();

  const id = await start(anchorAt(0));
  await ask(backend, id);

  const { id: sessionId, backendSessionId, activeTurn } = sessionOf(id);

  expect(activeTurn).toBeTruthy();
  expect(backendSessionId).toBeTruthy();

  await deleteDiscussion(id);

  expect(backend.closes).toEqual([
    { backendSessionId, persisted: true, midTurn: true },
  ]);
  expect(backend.log).toEqual([
    `tombstone ${id}`,
    `close ${sessionId}`,
    `annotations ${sessionId}`,
  ]);
  expect(sessionsOf(id)).toEqual([]);
});

it("retires a discussion deleted from another window through the change event", async () => {
  renderChat();
  await settle();

  const kept = await start(anchorAt(0));
  const removed = await start(anchorAt(1));
  await ask(backend, removed);

  const sessionId = sessionIdOf(removed);

  backend.catalog.delete(removed);
  act(() => {
    emitThreadChange({ projectId: PROJECT, threadId: removed, thread: null });
  });
  await settle();

  expect(threadIds()).toEqual([kept]);
  expect(sessionsOf(removed)).toEqual([]);
  expect(backend.log).toEqual([
    `close ${sessionId}`,
    `annotations ${sessionId}`,
  ]);
});

it("deletes from the thread header and the Discussions list in one click", async () => {
  renderChat();
  await settle();

  const fromHeader = await start(anchorAt(0));
  const fromList = await start(anchorAt(1));

  act(() => {
    discussion().reopen(fromHeader, { inPlace: true });
  });

  const card = screen.getAllByTestId("selection-mini-thread").at(0);
  if (!card) throw new Error("The opened discussion is not shown.");

  await clickDelete(card);

  expect(threadIds()).toEqual([fromList]);

  const list = screen.getByRole("region", { name: "Discussions" });

  await clickDelete(list);

  expect(threadIds()).toEqual([]);
  expect(backend.catalog.size).toBe(0);
  expect(within(list).getByText("No discussions yet.")).toBeInTheDocument();
});
