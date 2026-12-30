import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands, type ChatCheckoutStatus } from "../../bindings";
import { lookupChat, useChatStore } from "../../stores/chatStore";
import { useUIStore } from "../../stores/uiStore";
import { chatCatalogWithAgents } from "../../test/localChatCatalog";
import { setDaemonConnectionStateForTest } from "../../hooks/useDaemonConnectionState";
import { ChatWindow } from "./ChatWindow";

const store = useChatStore.getState;
const OK = { status: "ok", data: null } as const;
const mockCommands = () => ({
  getSupportedLocalChatHarnesses: vi
    .spyOn(commands, "getSupportedLocalChatHarnesses")
    .mockResolvedValue({ status: "ok", data: chatCatalogWithAgents() }),
  resolveChatCheckout: vi
    .spyOn(commands, "resolveChatCheckout")
    .mockResolvedValue({ kind: "valid" }),
  sendLocalChatMessage: vi
    .spyOn(commands, "sendLocalChatMessage")
    .mockResolvedValue({ status: "ok", data: true }),
  createLocalChatSession: vi
    .spyOn(commands, "createLocalChatSession")
    .mockResolvedValue(OK),
});
let mocked: ReturnType<typeof mockCommands>;
let id: string;

const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const transcript = () => within(screen.getByTestId("main-conversation"));
const delivery = () => screen.getByRole("status", { name: "Message delivery" });
const composer = () =>
  screen.getByTestId<HTMLTextAreaElement>("local-chat-composer");
const draft = () => useUIStore.getState().chatViews.drafts[id] ?? "";

function type(text: string) {
  fireEvent.change(composer(), { target: { value: text } });
}
function submit(text: string) {
  type(text);
  fireEvent.keyDown(composer(), { key: "Enter" });
}
/** Folder checks hang until the returned function answers them all. */
function holdChecks() {
  const held: ((status: ChatCheckoutStatus) => void)[] = [];
  mocked.resolveChatCheckout.mockImplementation(
    () =>
      new Promise((resolve) => {
        held.push(resolve);
      })
  );
  return (status: ChatCheckoutStatus) => {
    for (const resolve of held.splice(0)) resolve(status);
  };
}
const show = (sessionId = id) => (
  <MemoryRouter>
    <ChatWindow key={sessionId} sessionId={sessionId} />
  </MemoryRouter>
);

beforeEach(() => {
  mocked = mockCommands();
  vi.useFakeTimers();
  store().reset();
  id = store().openSession("Test", "/repo");
  store().setBackendSessionId(id, "backend");
  store().setSessionLifecycle(id, "idle");
});
afterEach(() => {
  setDaemonConnectionStateForTest(null);
  vi.useRealTimers();
  vi.restoreAllMocks();
});

it("shows a message at once, says what it waits for, then how to recover it", async () => {
  render(show());
  await pass(0);
  const answer = holdChecks();

  submit("first message");
  expect(transcript().getAllByText("first message")).toHaveLength(1);
  expect(composer().value).toBe("");
  submit("second message");
  expect(transcript().getAllByText("second message")).toHaveLength(1);

  await pass(499);
  expect(delivery()).toBeEmptyDOMElement();
  await pass(1);
  expect(delivery()).toHaveTextContent(
    "Checking the project folder… 1 more waiting to send."
  );
  expect(screen.queryByText(/Thinking/)).toBeNull();
  expect(
    screen.queryByRole("button", { name: "Move back to composer" })
  ).toBeNull();

  await pass(4_500);
  expect(delivery()).toHaveTextContent("Nothing was sent yet.");
  type("newer draft");
  fireEvent.click(
    screen.getByRole("button", { name: "Move back to composer" })
  );
  expect(draft()).toBe("first message\n\nnewer draft");
  await pass(0);

  await act(async () => {
    answer({ kind: "valid" });
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(mocked.sendLocalChatMessage.mock.calls.map((call) => call[1])).toEqual(
    ["second message"]
  );
  expect(transcript().getAllByText("second message")).toHaveLength(1);
  expect(delivery()).toBeEmptyDOMElement();
});

it("does not offer to take back what the daemon may already have", async () => {
  mocked.sendLocalChatMessage.mockReturnValue(new Promise(() => undefined));
  render(show());
  await pass(0);
  submit("slow provider");
  await pass(500);
  expect(delivery()).toHaveTextContent("to accept your message…");
  await pass(4_500);
  expect(delivery()).toHaveTextContent("Sending it again could run it twice.");
  expect(
    screen.queryByRole("button", { name: "Move back to composer" })
  ).toBeNull();
});

it("keeps a message written offline and sends it again on request", async () => {
  setDaemonConnectionStateForTest({ kind: "reconnecting", attempt: 1 });
  render(show());
  await pass(0);
  submit("offline message");
  expect(transcript().getAllByText("offline message")).toHaveLength(1);
  await pass(500);
  expect(delivery()).toHaveTextContent("Connecting to the Vertebrae daemon…");
  await pass(4_500);
  const card = within(screen.getByRole("region", { name: "Message not sent" }));
  expect(card.getByRole("alert")).toHaveTextContent(
    "Not sent. The Vertebrae daemon is not connected."
  );
  expect(card.getByText("offline message")).toBeVisible();
  expect(mocked.sendLocalChatMessage).not.toHaveBeenCalled();

  setDaemonConnectionStateForTest({ kind: "connected", epoch: 2 });
  fireEvent.click(card.getByRole("button", { name: "Send again" }));
  await pass(0);
  expect(mocked.sendLocalChatMessage).toHaveBeenCalledTimes(1);
  expect(transcript().getAllByText("offline message")).toHaveLength(1);
  expect(screen.queryByRole("region", { name: "Message not sent" })).toBeNull();
});

it("repeats a failed message in its card only once a later one follows it", async () => {
  mocked.sendLocalChatMessage.mockResolvedValue({
    status: "error",
    error: { message: "no", code: "send_failed" } as never,
  });
  render(show());
  await pass(0);
  const cards = () =>
    screen.getAllByRole("region", { name: "Message not sent" });

  submit("first failure");
  await pass(0);
  expect(cards()).toHaveLength(1);
  expect(screen.getAllByText("first failure")).toHaveLength(1);
  expect(transcript().getByText("first failure")).toBeVisible();

  submit("second failure");
  await pass(0);
  const [first, second] = cards();
  expect(first).toHaveTextContent("first failure");
  expect(second).not.toHaveTextContent("second failure");
  expect(transcript().getByText("second failure")).toBeVisible();
});

it("leaves a message with its own chat when the tab changes before a missing folder is reported", async () => {
  const other = store().startFreshSessionInNewTab("Other", "/other");
  const view = render(show());
  await pass(0);
  const answer = holdChecks();
  submit("for the first chat");

  view.rerender(show(other));
  await pass(600);
  expect(screen.queryByText("for the first chat")).toBeNull();
  expect(delivery()).toBeEmptyDOMElement();
  await act(async () => {
    answer({
      kind: "project_unavailable",
      project_root: "/repo",
      reason: "The project folder is missing.",
    });
    await vi.advanceTimersByTimeAsync(0);
  });
  expect(lookupChat(other)?.submissions).toBeUndefined();
  expect(screen.queryByRole("region", { name: "Message not sent" })).toBeNull();

  view.rerender(show());
  await pass(0);
  const card = within(screen.getByRole("region", { name: "Message not sent" }));
  expect(card.getByRole("alert")).toHaveTextContent(
    "The project folder is missing."
  );
  fireEvent.click(card.getByRole("button", { name: "Move to composer" }));
  expect(draft()).toBe("for the first chat");
});
