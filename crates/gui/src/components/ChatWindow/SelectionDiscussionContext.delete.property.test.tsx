import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import { useChatStore } from "../../stores/chatStore";
import { allPersistedLocalChatSessions } from "../../utils/localChatPersistence";
import {
  anchorAt,
  ask,
  deleteDiscussion,
  discussion,
  renderChat,
  resetDiscussions,
  sessionsOf,
  settle,
  start,
  type FakeBackend,
} from "./discussionDeleteFixture";
import { SelectionDiscussions } from "./selectionDiscussions";

vi.mock("../../bindings", async () =>
  (await import("../../test/discussionBindings")).discussionBindings()
);

interface Model {
  backend: FakeBackend;
  controller: SelectionDiscussions;
  live: string[];
  deleted: Set<string>;
  deletedSessions: Set<string>;
}

type TargetedOperation = (model: Model, target: string) => Promise<void>;

const TARGETED = {
  send: (model, target) => ask(model.backend, target),

  draft: (_, target) => {
    act(() => {
      discussion().setDraft(target, { question: "Unsent", comments: [] });
    });

    return Promise.resolve();
  },

  reopen: (_, target) => {
    act(() => {
      discussion().reopen(target, { inPlace: true });
    });

    return Promise.resolve();
  },

  delete: async (model, target) => {
    for (const session of sessionsOf(target))
      model.deletedSessions.add(session.id);

    await deleteDiscussion(target);

    model.live.splice(model.live.indexOf(target), 1);
    model.deleted.add(target);
  },
} satisfies Record<string, TargetedOperation>;

type Operation = "create" | "close" | keyof typeof TARGETED;

const OPERATIONS: Operation[] = [
  "create",
  "close",
  "send",
  "draft",
  "reopen",
  "delete",
];

async function perform(model: Model, operation: Operation, choice: number) {
  if (operation === "create") {
    model.live.push(await start(anchorAt(choice)));
    return;
  }

  if (operation === "close") {
    act(() => {
      discussion().reopen(null);
    });
    return;
  }

  const target = model.live[choice % model.live.length];

  if (target) await TARGETED[operation](model, target);
}

const sorted = (ids: Iterable<string>) => [...ids].sort();

function expectLiveDiscussionsOnly(model: Model) {
  const live = sorted(model.live);

  expect(discussion().anchorError).toBeNull();
  expect(
    sorted(model.controller.getSnapshot().threads.map(({ id }) => id))
  ).toEqual(live);
  expect(sorted(model.backend.catalog.keys())).toEqual(live);
}

function expectDeletedForgotten(model: Model) {
  const persisted = allPersistedLocalChatSessions();
  const open = useChatStore.getState().sessions;

  for (const id of model.deleted) {
    expect(sessionsOf(id)).toEqual([]);
    expect(model.controller.draft(id).question).toBe("");
  }

  for (const id of model.deletedSessions) {
    expect(model.backend.annotations.has(id)).toBe(false);
    expect(id in persisted).toBe(false);
    expect(id in open).toBe(false);
  }
}

function expectOthersUntouched(model: Model) {
  const persisted = allPersistedLocalChatSessions();

  for (const id of model.live) {
    const sessionId = model.controller.thread(id)?.sessionId;
    if (!sessionId) continue;

    expect(sessionId in persisted).toBe(true);
    expect(model.backend.annotations.has(sessionId)).toBe(true);
  }
}

afterEach(() => {
  useChatStore.getState().reset();
});

it("generated create, send, close, reopen and delete sequences leave nothing referring to deleted discussions", async () => {
  await hegel.testAsync(
    async (tc) => {
      const steps = tc.draw(
        gs.arrays(
          gs.tuples(
            gs.sampledFrom(OPERATIONS),
            gs.integers({ minValue: 0, maxValue: 11 })
          ),
          { minSize: 1, maxSize: 16 }
        )
      );
      const model: Model = {
        backend: resetDiscussions(),
        controller: new SelectionDiscussions(),
        live: [],
        deleted: new Set(),
        deletedSessions: new Set(),
      };
      const view = renderChat(model.controller);

      try {
        await settle();

        for (const [operation, choice] of steps) {
          await perform(model, operation, choice);
          await settle();

          expectLiveDiscussionsOnly(model);
          expectDeletedForgotten(model);
          expectOthersUntouched(model);
          expect(model.backend.closes.every(({ persisted }) => persisted)).toBe(
            true
          );
        }
      } finally {
        view.unmount();
      }
    },
    { seed: 0x9cc, testCases: 30 }
  );
});
