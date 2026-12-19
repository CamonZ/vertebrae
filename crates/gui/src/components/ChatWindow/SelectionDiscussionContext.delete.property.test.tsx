import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useChatStore } from "../../stores/chatStore";
import { allPersistedLocalChatSessions } from "../../query/localChatPersistence";
import { anchorAt, ask, deleteDiscussion, discussion, renderChat, resetDiscussions, sessionsOf, settle, start, type FakeBackend } from "./discussionDeleteFixture";
import { SelectionDiscussions } from "./selectionDiscussions";

vi.mock("../../bindings", async () => (await import("../../test/discussionBindings")).discussionBindings());

interface Model {
  backend: FakeBackend;
  controller: SelectionDiscussions;
  live: string[];
  deleted: Set<string>;
  deletedSessions: Set<string>;
}

const TARGETED = {
  send: (m: Model, target: string) => ask(m.backend, target),
  draft: (_: Model, target: string) => { act(() => { discussion().setDraft(target, { question: "Unsent", comments: [] }); }); return Promise.resolve(); },
  reopen: (_: Model, target: string) => { act(() => { discussion().reopen(target, { inPlace: true }); }); return Promise.resolve(); },
  delete: async (m: Model, target: string) => {
    for (const s of sessionsOf(target)) m.deletedSessions.add(s.id);
    await deleteDiscussion(target);
    m.live.splice(m.live.indexOf(target), 1);
    m.deleted.add(target);
  },
};

type Operation = "create" | "close" | keyof typeof TARGETED;
const OPERATIONS: Operation[] = ["create", "close", "send", "draft", "reopen", "delete"];
const sorted = (ids: Iterable<string>) => [...ids].sort();

afterEach(() => { useChatStore.getState().reset(); });

async function perform(model: Model, op: Operation, choice: number) {
  if (op === "create") { model.live.push(await start(anchorAt(choice))); return; }
  if (op === "close") { act(() => { discussion().reopen(null); }); return; }
  const target = model.live[choice % model.live.length];
  if (target) await TARGETED[op](model, target);
}

function checkInvariants(model: Model) {
  const live = sorted(model.live), persisted = allPersistedLocalChatSessions(), open = useChatStore.getState().sessions;
  expect(discussion().anchorError).toBeNull();
  expect(sorted(model.controller.getSnapshot().threads.map(({ id }) => id))).toEqual(live);
  expect(sorted(model.backend.catalog.keys())).toEqual(live);
  for (const id of model.deleted) {
    expect(sessionsOf(id)).toEqual([]);
    expect(model.controller.draft(id).question).toBe("");
  }
  for (const id of model.deletedSessions) {
    expect(model.backend.annotations.has(id)).toBe(false);
    expect(id in persisted).toBe(false);
    expect(id in open).toBe(false);
  }
  for (const id of model.live) {
    const sid = model.controller.thread(id)?.sessionId;
    if (!sid) continue;
    expect(sid in persisted).toBe(true);
    expect(model.backend.annotations.has(sid)).toBe(true);
  }
  expect(model.backend.closes.every(({ persisted: p }) => p)).toBe(true);
}

it("generated create, send, close, reopen and delete sequences leave nothing referring to deleted discussions", async () => {
  await hegel.testAsync(async (tc) => {
    const steps = tc.draw(gs.arrays(gs.tuples(gs.sampledFrom(OPERATIONS), gs.integers({ minValue: 0, maxValue: 11 })), { minSize: 1, maxSize: 16 }));
    const model: Model = { backend: resetDiscussions(), controller: new SelectionDiscussions(), live: [], deleted: new Set(), deletedSessions: new Set() };
    const view = renderChat(model.controller);
    try {
      await settle();
      for (const [op, choice] of steps) {
        await perform(model, op, choice);
        await settle();
        checkInvariants(model);
      }
    } finally { view.unmount(); }
  }, { seed: 0x9cc, testCases: 30 });
});
