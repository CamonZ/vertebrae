import { act, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { PendingComment } from "./assistantTextComments";
import { PendingCommentChips } from "./PendingCommentChips";
import type { OpenCommentRequest } from "./useCommentPins";

/*
 * Model: which queued comment is pinned (its card open) and which one is in
 * edit mode, across open requests from the transcript, chip presses, edits,
 * presses outside, removals, new comments, and the queue leaving and coming
 * back (another session's or discussion's queue shown in between).
 */

interface Model {
  queue: string[];
  pinned: string | null;
  editing: string | null;
  next: number;
  nonce: number;
}

const text = (id: string): PendingComment => ({
  kind: "text",
  id,
  responseId: "response-1",
  itemId: "item-1",
  quote: "carefully",
  contextBefore: "Read this ",
  contextAfter: ", then update the parser.",
  body: `About ${id}`,
});

const controls: {
  setQueue: (queue: string[]) => void;
  request: (request: OpenCommentRequest) => void;
} = { setQueue: () => {}, request: () => {} };

function Harness({
  destination,
  onActive,
}: {
  destination: "reply" | "question";
  onActive: (id: string | null) => void;
}) {
  const [queue, setQueue] = useState<string[]>([]);
  const [request, setRequest] = useState<OpenCommentRequest | null>(null);
  controls.setQueue = setQueue;
  controls.request = setRequest;
  return (
    <PendingCommentChips
      pendingComments={queue.map(text)}
      destination={destination}
      testId="chips"
      openCommentRequest={request}
      onActiveCommentChange={onActive}
      onRemoveComment={(id) => {
        setQueue((current) => current.filter((queued) => queued !== id));
      }}
      transcriptOf={() => null}
      onLeaveUp={() => false}
      onLeaveDown={() => {}}
    />
  );
}

const chip = (model: Model, id: string) =>
  screen.getByTestId(
    `local-chat-comment-icon-${String(model.queue.indexOf(id) + 1)}`
  );

const pick = (tc: hegel.TestCase, model: Model) => {
  tc.assume(model.queue.length > 0);
  return tc.draw(gs.sampledFrom(model.queue));
};

const setQueue = (model: Model, queue: string[]) => {
  model.queue = queue;
  if (model.pinned && !queue.includes(model.pinned)) {
    model.pinned = null;
    model.editing = null;
  }
  act(() => {
    controls.setQueue([...queue]);
  });
};

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    add: (_tc, model) => {
      setQueue(model, [...model.queue, `c${String(model.next++)}`]);
    },
    openFromTranscript: (tc, model) => {
      const id = pick(tc, model);
      model.pinned = id;
      act(() => {
        controls.request({ id, nonce: ++model.nonce });
      });
    },
    pressChip: (tc, model) => {
      const id = pick(tc, model);
      if (model.pinned === id) {
        model.pinned = null;
        model.editing = null;
      } else model.pinned = id;
      fireEvent.click(chip(model, id));
    },
    editShown: (tc, model) => {
      tc.assume(model.pinned !== null && model.editing !== model.pinned);
      const id = model.pinned as string;
      model.editing = id;
      const number = String(model.queue.indexOf(id) + 1);
      fireEvent.click(
        screen.getByRole("button", { name: `Edit comment ${number}` })
      );
    },
    pressOutside: (_tc, model) => {
      model.pinned = null;
      fireEvent.pointerDown(document.body);
    },
    removeElsewhere: (tc, model) => {
      const id = pick(tc, model);
      setQueue(
        model,
        model.queue.filter((queued) => queued !== id)
      );
    },
    queueLeavesAndReturns: (_tc, model) => {
      const queue = model.queue;
      setQueue(model, []);
      setQueue(model, queue);
    },
  },
  invariants: {
    cardAndEditorFollowThePin: {
      alwaysCheck: true,
      check: (_tc, model) => {
        const pressed = model.queue.filter(
          (id) => chip(model, id).getAttribute("aria-pressed") === "true"
        );
        expect(pressed).toEqual(model.pinned ? [model.pinned] : []);
        expect(
          screen.queryAllByTestId("local-chat-comment-popover")
        ).toHaveLength(model.pinned ? 1 : 0);
        expect(screen.queryByTestId("local-chat-comment-editor") !== null).toBe(
          model.pinned !== null && model.editing === model.pinned
        );
      },
    },
  },
};

it.each(["reply", "question"] as const)(
  "pins, edits and unpins queued %s comments as the model does",
  (destination) => {
    hegel.test(
      (tc) => {
        const model: Model = {
          queue: [],
          pinned: null,
          editing: null,
          next: 0,
          nonce: 0,
        };
        const onActive = vi.fn();
        const view = render(
          <Harness destination={destination} onActive={onActive} />
        );
        try {
          hegel.stateful.run(tc, machine, model, { stepCount: 20 });
          // The transcript highlights what the row shows.
          expect(onActive).toHaveBeenLastCalledWith(model.pinned);
        } finally {
          view.unmount();
        }
      },
      { testCases: 40 }
    );
  },
  120_000
);

it("re-opens a dismissed comment when the transcript asks for it again", () => {
  const onActive = vi.fn();
  render(<Harness destination="reply" onActive={onActive} />);
  act(() => {
    controls.setQueue(["a", "b"]);
  });
  act(() => {
    controls.request({ id: "b", nonce: 1 });
  });
  expect(screen.getByTestId("local-chat-comment-icon-2")).toHaveAttribute(
    "aria-pressed",
    "true"
  );
  expect(onActive).toHaveBeenLastCalledWith("b");

  fireEvent.pointerDown(document.body);
  expect(screen.queryByTestId("local-chat-comment-popover")).toBeNull();
  expect(onActive).toHaveBeenLastCalledWith(null);

  act(() => {
    controls.request({ id: "b", nonce: 2 });
  });
  expect(screen.getByTestId("local-chat-comment-popover")).toBeInTheDocument();
  expect(onActive).toHaveBeenLastCalledWith("b");
});
