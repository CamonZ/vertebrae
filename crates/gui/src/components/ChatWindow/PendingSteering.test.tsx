import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands } from "../../bindings";
import * as route from "../../hooks/localChatEventBridge";
import { useChatStore } from "../../stores/chatStore";
import {
  closeDesk,
  composer,
  end,
  items,
  open,
  openDesk,
  pass,
  pending,
  root,
  rows,
  show,
  steered,
  write,
} from "./pendingMessagesFixture";

beforeEach(openDesk);
afterEach(closeDesk);

const store = useChatStore.getState;

it.each(["claude", "codex", "acp"] as const)(
  "holds steering for %s until the agent reads it, after the tool that ran",
  async (harness) => {
    store().reset();
    open(harness);
    route.routeLocalChatToolCallEvent({
      ...root,
      harness,
      turn_id: "t1",
      tool_id: "tool",
      tool_name: "Bash",
      input: "{}",
      parent_tool_use_id: null,
    });
    let accept: () => void = () => undefined;
    const steer = vi.spyOn(commands, "steerLocalChatTurn").mockReturnValue(
      new Promise((resolve) => {
        accept = () => {
          resolve({ status: "ok", data: "t1" });
        };
      })
    );
    render(show());
    await pass();
    await write("look left", true);
    expect(steer).toHaveBeenCalledWith("backend", "t1", "look left");
    expect(composer().value).toBe("");
    const staged =
      "look leftSent to the running turn. The agent has not read it yet.";
    expect(items()).toEqual([staged]);
    expect(rows()).toEqual([]);

    // The queue stays usable meanwhile.
    await write("after");
    expect(items()).toEqual([staged, "afterQueuedCancel"]);

    // Codex accepts long before the agent reads it: that is no delivery.
    if (harness === "codex") accept();
    await pass(10_000);
    expect(items()).toHaveLength(2);
    act(() => {
      route.routeLocalChatToolResultEvent({
        ...root,
        harness,
        turn_id: "t1",
        tool_id: "tool",
        result: "done",
        is_error: false,
        parent_tool_use_id: null,
      });
      steered("look left");
      steered("look left");
    });
    accept();
    await pass();
    expect(rows()).toEqual(["tool", "look left"]);
    expect(items()).toEqual(["afterQueuedCancel"]);
  }
);

it("hands steering back when the turn ends without reading it", async () => {
  vi.spyOn(commands, "steerLocalChatTurn").mockResolvedValue({
    status: "ok",
    data: "t1",
  });
  render(show());
  await pass();
  await write("too slow", true);
  act(() => {
    end("t1");
  });
  const card = within(screen.getByRole("region", { name: "Message not sent" }));
  expect(card.getByText("too slow")).toBeVisible();
  expect(pending()).toBeNull();
  // The confirmation can still come, and is the truth.
  act(() => {
    steered("too slow");
  });
  expect(rows()).toEqual(["too slow"]);
  expect(screen.queryByRole("region", { name: "Message not sent" })).toBeNull();
});

it("keeps steering that the agent refused", async () => {
  vi.spyOn(commands, "steerLocalChatTurn").mockResolvedValue({
    status: "error",
    error: { SendFailed: "The requested turn is unavailable for steering" },
  });
  render(show());
  await pass();
  await write("turn left", true);
  const card = within(screen.getByRole("region", { name: "Message not sent" }));
  expect(card.getByRole("alert")).toHaveTextContent(
    "The requested turn is unavailable for steering"
  );
  fireEvent.click(card.getByRole("button", { name: "Move to composer" }));
  expect(composer().value).toBe("turn left");
});
