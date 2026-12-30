import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { Profiler } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands } from "../../bindings";
import { useChatStore } from "../../stores/chatStore";
import { required } from "../../test/required";
import {
  closeDesk,
  deliverNext,
  desk,
  EMPTY,
  end,
  items,
  openDesk,
  pass,
  pending,
  rows,
  show,
  transcript,
  write,
} from "./pendingMessagesFixture";

beforeEach(openDesk);
afterEach(closeDesk);

const store = useChatStore.getState;

it("stages follow-ups in order until each one's turn starts", async () => {
  render(show());
  await pass();
  for (const text of ["one", "same", "same"]) await write(text);
  expect(items()).toEqual([
    "oneQueuedCancel",
    "sameQueuedCancel",
    "sameQueuedCancel",
  ]);
  expect(within(transcript()).queryByText("one")).toBeNull();
  expect(
    screen.getByRole("status", { name: "Pending messages" })
  ).toHaveTextContent("Messages: 3 waiting.");

  await pass(10_000);
  expect(items()).toHaveLength(3);
  act(() => {
    end("t1");
  });
  expect(rows()).toEqual([]);
  act(() => {
    deliverNext("t2");
  });
  expect(rows()).toEqual(["one"]);
  expect(within(transcript()).getAllByText("one")).toHaveLength(1);
  expect(items()).toHaveLength(2);
  expect(desk.animate).toHaveBeenCalledTimes(1);
  act(() => {
    end("t2");
    deliverNext("t3");
    end("t3");
    deliverNext("t4");
  });
  await pass(10_000);
  expect(rows()).toEqual(["one", "same", "same"]);
  expect(pending()).toBeNull();
});

it("moves nothing for readers who prefer reduced motion", async () => {
  vi.mocked(window.matchMedia).mockImplementation(
    (query: string) =>
      ({
        matches: query.includes("reduce"),
        media: query,
        addEventListener: vi.fn(),
        removeEventListener: vi.fn(),
      }) as unknown as MediaQueryList
  );
  render(show());
  await pass();
  await write("quiet");
  act(() => {
    end("t1");
    deliverNext("t2");
  });
  expect(within(transcript()).getAllByText("quiet")).toHaveLength(1);
  expect(desk.animate).not.toHaveBeenCalled();
});

it("never draws a held message without saying why it is held", async () => {
  const held = { request_id: "held", prompt: "held message" };
  desk.view = {
    ...EMPTY,
    waiting: [held],
    paused: true,
    active: false,
    reason: "The previous turn failed",
  };
  const commits: { row: boolean; hold: boolean }[] = [];
  render(
    <Profiler
      id="chat"
      onRender={() =>
        commits.push({
          row: !!screen.queryByText(held.prompt),
          hold: !!screen.queryByText(/The previous turn failed/),
        })
      }
    >
      {show()}
    </Profiler>
  );
  await pass();
  expect(commits.at(-1)).toEqual({ row: true, hold: true });
  expect(commits.filter(({ row, hold }) => row && !hold)).toEqual([]);
});

it("keeps a message staged until the daemon confirms that it is cancelled", async () => {
  render(show());
  await pass();
  await write("keep");
  await write("drop");
  const answers: (() => void)[] = [];
  desk.queue.mockImplementation((_, action) => {
    const now = desk.view;
    if (typeof action === "string" || !("Cancel" in action))
      return Promise.resolve({ status: "ok", data: now });
    return new Promise((resolve) => {
      answers.push(() => {
        desk.view = {
          ...desk.view,
          waiting: desk.view.waiting.filter(
            (q) => q.request_id !== action.Cancel
          ),
          cancelled: [action.Cancel],
        };
        resolve({ status: "ok", data: desk.view });
      });
    });
  });
  const cancel = screen.getByRole("button", {
    name: "Cancel",
    description: "drop",
  });
  cancel.focus();
  fireEvent.click(cancel);
  expect(items()[1]).toBe("dropCancelling…Cancel");
  expect(cancel).toBeDisabled();
  await pass(4_000);
  expect(items()).toHaveLength(2);
  act(() => {
    answers.forEach((answer) => {
      answer();
    });
  });
  await pass();
  expect(items()).toEqual(["keepQueuedCancel"]);
  expect(rows()).toEqual([]);
});

it("says when it was too late to cancel, then shows the message once", async () => {
  render(show());
  await pass();
  await write("late");
  const prompt = required(desk.view.waiting[0]);
  desk.view = { ...desk.view, waiting: [], dispatched: prompt };
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await pass();
  expect(items()).toEqual([
    "lateToo late to cancel. It was already handed to the agent.",
  ]);
  desk.view = { ...EMPTY, waiting: [prompt] };
  act(() => {
    end("t1");
    deliverNext("t2");
  });
  await pass(6_000);
  expect(rows()).toEqual(["late"]);
  expect(pending()).toBeNull();
});

it("keeps a message whose cancellation failed", async () => {
  render(show());
  await pass();
  await write("stay");
  desk.queue.mockRejectedValue(new Error("offline"));
  fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
  await pass();
  expect(items()).toEqual(["stayCould not cancel. Still queued.Cancel"]);
});

it("finds the daemon's queue again after a restart and other tabs", async () => {
  desk.view = {
    ...EMPTY,
    waiting: [
      { request_id: "a", prompt: "same" },
      { request_id: "b", prompt: "same" },
    ],
  };
  const other = store().startFreshSessionInNewTab("Other", "/other");
  const ui = render(show());
  await pass();
  expect(items()).toHaveLength(2);
  ui.rerender(show(other));
  await pass();
  expect(pending()).toBeNull();
  act(() => {
    end("t1");
    deliverNext("t2");
  });
  ui.rerender(show());
  await pass(6_000);
  expect(items()).toEqual(["sameQueuedCancel"]);
  expect(rows()).toEqual(["same"]);
});

it("shows a delivery whose event was lost while reconnecting", async () => {
  render(show());
  await pass();
  await write("missed");
  desk.view = EMPTY;
  await pass(2_000);
  expect(items()).toEqual([
    "missedHanded to the agent. Its turn has not started yet.",
  ]);
  await pass(2_000);
  expect(rows()).toEqual(["missed"]);
  expect(pending()).toBeNull();
});

it("queues again under the same request when the answer was lost", async () => {
  render(show());
  await pass();
  desk.submit.mockRejectedValueOnce(new Error("connection reset"));
  await write("unsure");
  const card = within(screen.getByRole("region", { name: "Message not sent" }));
  expect(card.getByRole("alert")).toHaveTextContent("may not have arrived");
  fireEvent.click(card.getByRole("button", { name: "Send again" }));
  await pass();
  const requests = desk.submit.mock.calls.map(([, request]) => request);
  expect(requests).toHaveLength(2);
  expect(new Set(requests).size).toBe(1);
  expect(items()).toEqual(["unsureQueuedCancel"]);
});

it("moves a message to the queue when an idle chat's daemon is paused", async () => {
  act(() => {
    end("t1");
  });
  vi.spyOn(commands, "sendLocalChatMessage").mockImplementation((_, prompt) => {
    desk.view = {
      ...EMPTY,
      paused: true,
      active: false,
      reason: "The previous turn failed",
      waiting: [{ request_id: "daemon-id", prompt }],
    };
    return Promise.resolve({ status: "ok", data: false });
  });
  render(show());
  await pass();
  await write("hello");
  expect(items()).toEqual(["helloQueuedCancel"]);
  expect(rows()).toEqual([]);
  await pass(2_000);
  expect(screen.getByText("Paused · The previous turn failed")).toBeVisible();
});
