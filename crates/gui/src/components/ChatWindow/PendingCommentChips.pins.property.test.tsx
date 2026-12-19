import { act, fireEvent, render, screen } from "@testing-library/react";
import { useState } from "react";
import { expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { PendingComment } from "./assistantTextComments";
import { PendingCommentChips } from "./PendingCommentChips";
import type { OpenCommentRequest } from "./useCommentPins";

interface Model { queue: string[]; pinned: string | null; editing: string | null; next: number; nonce: number; }
const text = (id: string): PendingComment => ({
  kind: "text", id, responseId: "response-1", itemId: "item-1",
  quote: "carefully", contextBefore: "Read this ", contextAfter: ", then update the parser.", body: `About ${id}`,
});

const controls: { setQueue: (q: string[]) => void; request: (r: OpenCommentRequest) => void } = { setQueue: () => {}, request: () => {} };

function Harness({ destination, onActive }: { destination: "reply" | "question"; onActive: (id: string | null) => void }) {
  const [queue, setQueue] = useState<string[]>([]);
  const [request, setRequest] = useState<OpenCommentRequest | null>(null);
  controls.setQueue = setQueue; controls.request = setRequest;
  return (
    <PendingCommentChips pendingComments={queue.map(text)} destination={destination} testId="chips"
      openCommentRequest={request} onActiveCommentChange={onActive}
      onRemoveComment={(id) => { setQueue((q) => q.filter((x) => x !== id)); }}
      transcriptOf={() => null} onLeaveUp={() => false} onLeaveDown={() => {}} />
  );
}

const chip = (m: Model, id: string) => screen.getByTestId(`local-chat-comment-icon-${String(m.queue.indexOf(id) + 1)}`);
const pick = (tc: hegel.TestCase, m: Model) => { tc.assume(m.queue.length > 0); return tc.draw(gs.sampledFrom(m.queue)); };
const setQueue = (m: Model, queue: string[]) => {
  m.queue = queue;
  if (m.pinned && !queue.includes(m.pinned)) { m.pinned = null; m.editing = null; }
  act(() => { controls.setQueue([...queue]); });
};

const machine: hegel.stateful.StateMachine<Model> = {
  rules: {
    add: (_tc, m) => { setQueue(m, [...m.queue, `c${String(m.next++)}`]); },
    openFromTranscript: (tc, m) => { const id = pick(tc, m); m.pinned = id; act(() => { controls.request({ id, nonce: ++m.nonce }); }); },
    pressChip: (tc, m) => { const id = pick(tc, m); if (m.pinned === id) { m.pinned = null; m.editing = null; } else m.pinned = id; fireEvent.click(chip(m, id)); },
    editShown: (tc, m) => {
      tc.assume(m.pinned !== null && m.editing !== m.pinned);
      const id = m.pinned as string; m.editing = id;
      fireEvent.click(screen.getByRole("button", { name: `Edit comment ${String(m.queue.indexOf(id) + 1)}` }));
    },
    pressOutside: (_tc, m) => { m.pinned = null; fireEvent.pointerDown(document.body); },
    removeElsewhere: (tc, m) => { const id = pick(tc, m); setQueue(m, m.queue.filter((x) => x !== id)); },
    queueLeavesAndReturns: (_tc, m) => { const q = m.queue; setQueue(m, []); setQueue(m, q); },
  },
  invariants: {
    cardAndEditorFollowThePin: {
      alwaysCheck: true,
      check: (_tc, m) => {
        expect(m.queue.filter((id) => chip(m, id).getAttribute("aria-pressed") === "true")).toEqual(m.pinned ? [m.pinned] : []);
        expect(screen.queryAllByTestId("local-chat-comment-popover")).toHaveLength(m.pinned ? 1 : 0);
        expect(screen.queryByTestId("local-chat-comment-editor") !== null).toBe(m.pinned !== null && m.editing === m.pinned);
      },
    },
  },
};

it.each(["reply", "question"] as const)("pins, edits and unpins queued %s comments as the model does", (destination) => {
  hegel.test((tc) => {
    const model: Model = { queue: [], pinned: null, editing: null, next: 0, nonce: 0 };
    const onActive = vi.fn();
    const view = render(<Harness destination={destination} onActive={onActive} />);
    try { hegel.stateful.run(tc, machine, model, { stepCount: 20 }); expect(onActive).toHaveBeenLastCalledWith(model.pinned); }
    finally { view.unmount(); }
  }, { testCases: 40 });
}, 120_000);

it("re-opens a dismissed comment when the transcript asks for it again", () => {
  const onActive = vi.fn();
  render(<Harness destination="reply" onActive={onActive} />);
  act(() => { controls.setQueue(["a", "b"]); });
  act(() => { controls.request({ id: "b", nonce: 1 }); });
  expect(screen.getByTestId("local-chat-comment-icon-2")).toHaveAttribute("aria-pressed", "true");
  expect(onActive).toHaveBeenLastCalledWith("b");
  fireEvent.pointerDown(document.body);
  expect(screen.queryByTestId("local-chat-comment-popover")).toBeNull();
  expect(onActive).toHaveBeenLastCalledWith(null);
  act(() => { controls.request({ id: "b", nonce: 2 }); });
  expect(screen.getByTestId("local-chat-comment-popover")).toBeInTheDocument();
  expect(onActive).toHaveBeenLastCalledWith("b");
});
