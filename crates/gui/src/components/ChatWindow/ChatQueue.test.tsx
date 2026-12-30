import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, expect, it, vi } from "vitest";
import { commands } from "../../bindings";
import { lookupChat, useChatStore } from "../../stores/chatStore";
import { ChatQueue } from "./ChatQueue";

beforeEach(() => {
  useChatStore.getState().reset();
});

it.each(["Resume", "Discard"])(
  "routes %s to the daemon for the displayed queue",
  async (action) => {
    const store = useChatStore.getState();
    const id = store.openSession("Queue", "/repo");
    store.setBackendSessionId(id, "backend");
    store.setSessionLifecycle(id, "idle");
    const session = lookupChat(id);
    if (!session) throw new Error("Missing session");
    const waiting = [{ request_id: "r1", prompt: "waiting message" }];
    const command = vi
      .spyOn(commands, "localChatDeliveryQueue")
      .mockImplementation((_, input) => {
        if (input !== "Inspect") waiting.splice(0);
        return Promise.resolve({
          status: "ok" as const,
          data: {
            reason: "The previous turn failed",
            waiting: [...waiting],
            paused: waiting.length > 0,
            active: false,
            uncertain: null,
            dispatched: null,
            cancelled: [],
          },
        });
      });
    const ui = render(<ChatQueue session={session} busy={false} />);
    expect(await screen.findByText("waiting message")).toBeTruthy();
    expect(screen.getByText(/previous turn failed/)).toBeTruthy();
    fireEvent.click(screen.getByText(action + " queue"));
    await waitFor(() => {
      expect(screen.queryByText("waiting message")).toBeNull();
    });
    expect(command).toHaveBeenCalledWith(
      "backend",
      action === "Resume" ? "Resume" : { Discard: ["r1"] }
    );
    ui.unmount();
    command.mockRestore();
  }
);

it.each(["Handled", "Retry"] as const)(
  "requires an explicit %s decision for the uncertain request",
  async (choice) => {
    const store = useChatStore.getState();
    const id = store.openSession("Uncertain", "/repo");
    store.setBackendSessionId(id, "uncertain-backend");
    store.setSessionLifecycle(id, "idle");
    const session = lookupChat(id);
    if (!session) throw new Error("Missing session");
    const command = vi
      .spyOn(commands, "localChatDeliveryQueue")
      .mockResolvedValue({
        status: "ok",
        data: {
          reason: "Delivery uncertain",
          waiting: [],
          paused: true,
          active: false,
          uncertain: { request_id: "attempt", prompt: "repeat" },
          dispatched: null,
          cancelled: [],
        },
      });
    const ui = render(<ChatQueue session={session} busy={false} />);
    expect(await screen.findByText("repeat")).toBeTruthy();
    expect(screen.queryByText("Resume queue")).toBeNull();
    expect(command.mock.calls.every(([, action]) => action === "Inspect")).toBe(
      true
    );
    fireEvent.click(
      screen.getByText(choice === "Handled" ? "Mark handled" : "Queue again")
    );
    await waitFor(() => {
      expect(command).toHaveBeenCalledWith("uncertain-backend", {
        [choice]: "attempt",
      });
    });
    ui.unmount();
    command.mockRestore();
  }
);
