import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands, type ChatCheckoutStatus } from "../bindings";
import { phaseOf } from "../chat/chatSession";
import { submissionsOf } from "../chat/submissions";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { required } from "../test/required";
import { resolveSessionCheckout } from "./localChatCheckout";
import { emptyChatAssociation } from "../utils/chatAssociation/defaultWorktree";
import {
  retrySubmission,
  submitMessage,
  takeBackSubmission,
} from "./localChatOutbox";
import { isPreparingTurn } from "./localChatTurnDelivery";
import { closeChatPane } from "./useChatPaneManagement";
import { dispatchChatCommand } from "./useLocalChat";

const store = useChatStore.getState;
const OK = { status: "ok", data: null } as const;
const mockCommands = () => ({
  resolveChatCheckout: vi
    .spyOn(commands, "resolveChatCheckout")
    .mockResolvedValue({ kind: "valid" }),
  createLocalChatSession: vi
    .spyOn(commands, "createLocalChatSession")
    .mockResolvedValue(OK),
  sendLocalChatMessage: vi
    .spyOn(commands, "sendLocalChatMessage")
    .mockResolvedValue({ status: "ok", data: true }),
  closeLocalChatSession: vi
    .spyOn(commands, "closeLocalChatSession")
    .mockResolvedValue(OK),
});
let mocked: ReturnType<typeof mockCommands>;
let id: string;

const chat = () => required(lookupChat(id));
const unsent = () => required(submissionsOf(chat())[0]);
const rows = () =>
  chat().messages.map((m) => (m.kind === "user" ? m.text : m.kind));

beforeEach(() => {
  mocked = mockCommands();
  store().reset();
  id = store().openSession("Test", "/repo");
});
afterEach(() => {
  vi.restoreAllMocks();
});

function idle() {
  store().setBackendSessionId(id, "backend");
  store().setSessionLifecycle(id, "idle");
}

function idleInDeletedWorktree() {
  store().setSessionAssociation(id, {
    ...emptyChatAssociation,
    worktreePath: "/gone",
    branch: "b",
    selectedWorktree: true,
  });
  idle();
  mocked.resolveChatCheckout.mockResolvedValue({
    kind: "recovered_to_project_root",
    project_root: "/repo",
    worktree: { path: "/repo", branch: "master" },
  });
}

it("launches where another check just moved the chat", async () => {
  idleInDeletedWorktree();
  // The open chat's own check answers first, so the message's check sees nothing left to recover.
  const own = resolveSessionCheckout(id);
  const sent = submitMessage(id, "hello");
  await Promise.all([own, sent]);

  expect(mocked.sendLocalChatMessage).not.toHaveBeenCalled();
  expect(mocked.closeLocalChatSession).toHaveBeenCalledWith("backend");
  expect(mocked.createLocalChatSession).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ working_dir: "/repo", initial_prompt: "hello" })
  );
  expect(rows()).toEqual(["hello"]);
});

it("retries a refused message on a new session without repeating its row", async () => {
  idle();
  mocked.sendLocalChatMessage.mockResolvedValue({
    status: "error",
    error: {
      message: "Session not found: backend",
      code: "send_failed",
    } as never,
  });
  await submitMessage(id, "hello");
  expect(unsent()).toMatchObject({
    kind: "unsent",
    inTranscript: true,
    uncertain: false,
  });
  expect(phaseOf(chat()).backend).toBeNull();

  await retrySubmission(id, unsent().id);
  expect(mocked.createLocalChatSession).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ initial_prompt: "hello" })
  );
  expect(rows()).toEqual(["hello"]);
  expect(chat().submissions).toBeUndefined();
});

it.each([
  ["a daemon that never answered", { message: "connection reset" }, true],
  ["a daemon that refused", { message: "no", code: "send_failed" }, false],
  ["a provider that refused", { SendFailed: "no" }, false],
])("says whether %s may have run the message", async (_, error, uncertain) => {
  idle();
  mocked.sendLocalChatMessage.mockResolvedValue({
    status: "error",
    error: error as never,
  });
  await submitMessage(id, "hello");
  expect(unsent()).toMatchObject({ kind: "unsent", uncertain });
});

it("ignores a launch's late folder check once its tab was closed", async () => {
  let answer: (status: ChatCheckoutStatus) => void = () => undefined;
  mocked.resolveChatCheckout.mockReturnValue(
    new Promise((resolve) => {
      answer = resolve;
    })
  );
  const sent = submitMessage(id, "hello");
  expect(rows()).toEqual(["hello"]);
  closeChatPane(required(store().paneLayout.order[0]).id);
  answer({ kind: "valid" });
  await sent;

  expect(mocked.createLocalChatSession).not.toHaveBeenCalled();
  expect(unsent()).toMatchObject({
    kind: "unsent",
    reason: "The chat was closed before this message was sent.",
  });
});

it("names the chat only after the message was accepted", async () => {
  id = store().startFreshSessionInNewTab("New Chat", "/repo");
  idle();
  const infer = vi
    .spyOn(commands, "inferLocalChatSessionTitle")
    .mockResolvedValue({ status: "error", error: { message: "no" } });
  let accept: () => void = () => undefined;
  mocked.sendLocalChatMessage.mockReturnValue(
    new Promise((resolve) => {
      accept = () => {
        resolve({ status: "ok", data: true });
      };
    })
  );
  const sent = submitMessage(id, "Fix the parser");
  await vi.waitFor(() => {
    expect(mocked.sendLocalChatMessage).toHaveBeenCalled();
  });
  expect(infer).not.toHaveBeenCalled();
  accept();
  await sent;
  expect(infer).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ initial_prompts: ["Fix the parser"] })
  );
});

it("holds the messages behind one that failed, and sends a later one", async () => {
  idle();
  mocked.resolveChatCheckout.mockResolvedValueOnce({
    kind: "project_unavailable",
    project_root: "/repo",
    reason: "The project folder is missing.",
  });
  await Promise.all([submitMessage(id, "first"), submitMessage(id, "second")]);
  expect(mocked.sendLocalChatMessage).not.toHaveBeenCalled();
  expect(submissionsOf(chat())).toMatchObject([
    { kind: "unsent", text: "first", reason: "The project folder is missing." },
    {
      kind: "unsent",
      text: "second",
      reason: "An earlier message was not sent.",
    },
  ]);

  await submitMessage(id, "third");
  expect(mocked.sendLocalChatMessage.mock.calls.map((call) => call[1])).toEqual(
    ["third"]
  );
});

it("does not clear a chat whose message still waits", async () => {
  idle();
  let answer: (status: ChatCheckoutStatus) => void = () => undefined;
  mocked.resolveChatCheckout.mockReturnValue(
    new Promise((resolve) => {
      answer = resolve;
    })
  );
  const sent = submitMessage(id, "hello");
  expect(await dispatchChatCommand(id, "/clear")).toBe(true);
  expect(mocked.closeLocalChatSession).not.toHaveBeenCalled();
  answer({ kind: "valid" });
  await sent;
  expect(mocked.sendLocalChatMessage).toHaveBeenCalledTimes(1);
  expect(rows()).toEqual(["error", "hello"]);
});

/** Submits a message in a moved chat, up to the pending close of its old agent. */
async function submitUntilOldAgentCloses() {
  idleInDeletedWorktree();
  let closed: () => void = () => undefined;
  mocked.closeLocalChatSession.mockReturnValue(
    new Promise((resolve) => {
      closed = () => {
        resolve(OK);
      };
    })
  );
  const sent = submitMessage(id, "first");
  await vi.waitFor(() => {
    expect(mocked.closeLocalChatSession).toHaveBeenCalledWith("backend");
  });
  return { closed, sent };
}

it("sends only the next message when one is taken back while the old agent closes", async () => {
  const { closed, sent } = await submitUntilOldAgentCloses();
  const next = submitMessage(id, "second");
  takeBackSubmission(id, unsent());
  closed();
  await Promise.all([sent, next]);

  expect(mocked.createLocalChatSession).toHaveBeenCalledExactlyOnceWith(
    expect.objectContaining({ working_dir: "/repo", initial_prompt: "second" })
  );
  expect(rows()).toEqual(["second"]);
  expect(chat().submissions).toBeUndefined();
});

it("launches nothing for a message held while the old agent closes", async () => {
  const { closed, sent } = await submitUntilOldAgentCloses();
  store().dispatch(id, {
    domain: "submission",
    kind: "hold",
    reason: "Stopped.",
  });
  await sent;
  closed();
  await vi.waitFor(() => {
    expect(isPreparingTurn(id)).toBe(false);
  });

  expect(mocked.createLocalChatSession).not.toHaveBeenCalled();
  expect(rows()).toEqual([]);
  expect(phaseOf(chat()).kind).not.toBe("error");
  expect(unsent()).toMatchObject({ kind: "unsent", text: "first" });

  await retrySubmission(id, unsent().id);
  expect(mocked.createLocalChatSession).toHaveBeenCalledTimes(1);
  expect(rows()).toEqual(["first"]);
});
