import { optionalPhase, phaseOf } from "../chat/chatSession";
import { useUIStore } from "../stores/uiStore";
/**
 * Model-based test of asking the backend for standbys (`standBy`,
 * `takeStandbyId`, `releaseStandby`). A Hegel state machine writes drafts
 * with changing launch settings, sends, leaves chats, ends sessions and
 * switches projects while path lookups and backend commands are still
 * unanswered, and answers them later: lookups in any order, backend
 * commands in the order they were issued, as the backend's pool takes them.
 *
 * The backend here is the pool's contract, not its code: one standby per
 * chat, replaced by a newer launch, never started under a live id, taken by
 * a create with the same id and launch, closed by any other create.
 *
 * - a standby is never asked for a gate chat, with a first turn, or under
 *   an id a create was already issued for;
 * - an id is only ever asked to stand by for one launch, so the backend
 *   never has to close a standby before it can start its replacement;
 * - no create is issued under an id that is already live;
 * - once everything a chat set off is answered, a standby the backend holds
 *   for it is one a send can still take: none outlives its draft, chat or
 *   project;
 * - once everything a chat set off is answered, a draft the backend did not
 *   decline has a
 *   standby for its latest launch, and a send then takes that standby.
 */
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { commands } from "../bindings";
import type { CreateLocalChatSessionInput } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import type { ChatSession } from "../stores/chatStore";
import {
  newBackendSessionId,
  releaseStandby,
  sessionLaunchInput,
  standBy,
  takeStandbyId,
} from "./localChatLaunch";

vi.mock("./useChatAssociation", () => ({
  associationRecordingTarget: () => ({ worktreePath: null, branch: null }),
}));
vi.mock("../bindings", () => ({
  commands: {
    getCurrentProjectPath: vi.fn(),
    prewarmLocalChatSession: vi.fn(),
    releaseLocalChatStandby: vi.fn(),
  },
}));
const mocked = vi.mocked(commands);

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

/** `chat-here` says where it runs; `chat-anywhere` needs the project path. */
const CHATS = ["chat-here", "chat-anywhere"];
/** Mostly the one that needs a lookup: it has every race the other has. */
const chatGen = gs.sampledFrom(["chat-anywhere", "chat-anywhere", "chat-here"]);
const MODELS = ["model-a", "model-b"];

/** What a standby or session was started with, apart from its first turn. */
function launchOf(input: CreateLocalChatSessionInput): string {
  return JSON.stringify({ ...input, initial_prompt: null });
}

/** Something a chat is still waiting on. */
interface Pending {
  chatId: string;
  run: () => void;
}

interface Machine {
  /** Path lookups not yet answered. */
  lookups: Pending[];
  /** Backend commands not yet run, oldest first. */
  commands: Pending[];
  /** The chat whose rule is running. */
  acting: string;
  /** Backend: the standby of each chat. */
  standing: Map<string, { id: string; launch: string }>;
  /** Backend: live session ids. */
  live: Set<string>;
  /** Backend: whether the harness in use starts ahead. */
  startsAhead: boolean;
  /** The launch each id was asked to stand by for. */
  asked: Map<string, string>;
  /** Ids creates were issued for. */
  created: Set<string>;
  /** Backend: how many times it closed everything. */
  closures: number;
  /** Model: chats with a draft whose latest standby was not declined. */
  drafted: Set<string>;
  violations: string[];
  log: string[];
}

function chat(id: string): ChatSession | undefined {
  return useChatStore.getState().sessions[id];
}

function patch(id: string, change: Partial<ChatSession>) {
  const sessions = useChatStore.getState().sessions;
  useChatStore.setState({
    sessions: { ...sessions, [id]: { ...sessions[id], ...change } },
  });
}

function openChats() {
  useChatStore.setState({
    sessions: Object.fromEntries(
      CHATS.map((id) => [
        id,
        {
          id,
          harness: "claude",
          projectPath: id === "chat-here" ? "/project" : undefined,
          selectedModelId: MODELS[0],
          messages: [],
        } as unknown as ChatSession,
      ])
    ),
  });
}

/** Ids are minted from the clock; each one is asked for at a later moment. */
function later() {
  vi.setSystemTime(Date.now() + 1);
}

/** Lets what an answer set off run. */
async function flush() {
  for (let turn = 0; turn < 20; turn += 1) await Promise.resolve();
}

function backend(m: Machine) {
  mocked.getCurrentProjectPath.mockImplementation(
    () =>
      new Promise((resolve) =>
        m.lookups.push({
          chatId: m.acting,
          run: () => resolve({ status: "ok", data: "/project" }),
        })
      )
  );
  mocked.prewarmLocalChatSession.mockImplementation((input) => {
    const { chat_session_id: chatId, backend_session_id: id } = input;
    if (chat(chatId)?.gate) m.violations.push(`${chatId} is a gate chat`);
    if (input.initial_prompt != null) m.violations.push("has a first turn");
    if (m.created.has(id)) m.violations.push(`${id} was already created`);
    const launch = launchOf(input);
    if ((m.asked.get(id) ?? launch) !== launch) {
      m.violations.push(`${id} was asked to stand by for a second launch`);
    }
    m.asked.set(id, launch);
    return new Promise((resolve) =>
      m.commands.push({
        chatId,
        run: () => {
          const stands = m.startsAhead && !m.live.has(id);
          if (stands) m.standing.set(chatId, { id, launch: launchOf(input) });
          else if (!m.startsAhead) m.drafted.delete(chatId);
          resolve({ status: "ok", data: stands });
        },
      })
    );
  });
  mocked.releaseLocalChatStandby.mockImplementation(
    (chatId) =>
      new Promise((resolve) =>
        m.commands.push({
          chatId,
          run: () => {
            m.standing.delete(chatId);
            resolve({ status: "ok", data: null });
          },
        })
      )
  );
}

/** What the backend does with a create; returns whether it took a standby. */
function create(m: Machine, input: CreateLocalChatSessionInput): boolean {
  const id = input.backend_session_id;
  if (m.live.has(id)) m.violations.push(`${id} created while live`);
  const standby = m.standing.get(input.chat_session_id);
  m.standing.delete(input.chat_session_id);
  m.live.add(id);
  return standby?.id === id && standby.launch === launchOf(input);
}

/** Whether nothing `chatId` set off is still unanswered. */
function answered(m: Machine, chatId: string) {
  return ![...m.lookups, ...m.commands].some(
    (pending) => pending.chatId === chatId
  );
}

const machine: hegel.stateful.StateMachine<Machine> = {
  rules: {
    /** The draft changes, or a launch setting under it does. */
    async write(tc, m) {
      const id = tc.draw(chatGen);
      if (optionalPhase(chat(id))?.backend) return;
      patch(id, { selectedModelId: tc.draw(gs.sampledFrom(MODELS)) });
      m.startsAhead = tc.draw(gs.integers({ maxValue: 4 })) > 0;
      m.drafted.add(id);
      m.log.push(`write ${id}`);
      later();
      m.acting = id;
      void standBy(id);
      await flush();
    },
    async send(tc, m) {
      const id = tc.draw(chatGen);
      const session = chat(id);
      if (!session || phaseOf(session).backend) return;
      const settled = answered(m, id);
      const standby = m.standing.get(id);
      later();
      const backendSessionId = takeStandbyId(id) ?? newBackendSessionId(id);
      patch(id, { backendSessionId });
      m.created.add(backendSessionId);
      const input = sessionLaunchInput(session, backendSessionId, "/project");
      const expectsStandby =
        settled && m.drafted.has(id) && standby?.launch === launchOf(input);
      m.drafted.delete(id);
      m.log.push(`send ${id}`);
      const closures = m.closures;
      m.commands.push({
        chatId: id,
        run: () => {
          const took = create(m, input);
          if (expectsStandby && closures === m.closures && !took) {
            m.violations.push(`${id} was sent without its standby`);
          }
        },
      });
    },
    /** The chat's view goes away. */
    async leave(tc, m) {
      const id = tc.draw(chatGen);
      m.drafted.delete(id);
      m.log.push(`leave ${id}`);
      releaseStandby(id);
      await flush();
    },
    /** A started session ends; its chat can be written in again. */
    async end(tc, m) {
      const id = tc.draw(chatGen);
      const backendSessionId = optionalPhase(chat(id))?.backend;
      if (!backendSessionId || !m.live.has(backendSessionId)) return;
      m.live.delete(backendSessionId);
      patch(id, { backendSessionId: undefined });
      m.log.push(`end ${id}`);
    },
    /** The backend closes everything it holds; unanswered commands land after. */
    async switchProject(tc, m) {
      // Rarer than the rest, or little ever gets to stand by.
      if (tc.draw(gs.integers({ maxValue: 3 })) > 0) return;
      m.standing.clear();
      m.live.clear();
      m.closures += 1;
      m.drafted.clear();
      useUIStore.getState().resetChatStandby();
      openChats();
      m.log.push("switch project");
    },
    /** A lookup answers, the backend runs its next command, or all do. */
    async answer(tc, m) {
      const which = tc.draw(
        gs.sampledFrom(["lookup", "command", "everything"])
      );
      if (which === "lookup" && m.lookups.length > 0) {
        const at = tc.draw(gs.integers({ maxValue: m.lookups.length - 1 }));
        m.lookups.splice(at, 1)[0].run();
      } else if (which === "command") {
        m.commands.shift()?.run();
      } else {
        for (
          let round = 0;
          round < 50 && m.lookups.length + m.commands.length > 0;
          round += 1
        ) {
          m.lookups.shift()?.run();
          m.commands.shift()?.run();
          await flush();
        }
      }
      m.log.push(which);
      await flush();
    },
  },
  invariants: {
    contract: {
      alwaysCheck: true,
      check: (_tc, m) =>
        check(
          m.violations.length === 0,
          `${m.violations[0]}\nafter: ${m.log.join(" → ")}`
        ),
    },
    /** Holds for every chat with nothing left unanswered. */
    nothingLeaksOrLags: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const { reserved } = useUIStore.getState().connection;
        for (const [chatId, standby] of m.standing) {
          if (!answered(m, chatId)) continue;
          check(
            reserved[chatId]?.backendSessionId === standby.id,
            `${standby.id} stands by for ${chatId} with nothing to take it\nafter: ${m.log.join(" → ")}`
          );
        }
        for (const chatId of m.drafted) {
          if (!answered(m, chatId)) continue;
          const wanted = launchOf(
            sessionLaunchInput(
              chat(chatId)!,
              reserved[chatId]?.backendSessionId ?? "",
              "/project"
            )
          );
          check(
            m.standing.get(chatId)?.launch === wanted,
            `${chatId} has no standby for its draft\nafter: ${m.log.join(" → ")}`
          );
        }
      },
    },
  },
};

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
});

afterEach(() => {
  vi.useRealTimers();
});

test(
  "a standby is asked for, taken once, and given up without leaking",
  () =>
    hegel.testAsync(
      async (tc) => {
        const m: Machine = {
          lookups: [],
          commands: [],
          standing: new Map(),
          live: new Set(),
          startsAhead: true,
          acting: CHATS[0],
          closures: 0,
          asked: new Map(),
          created: new Set(),
          drafted: new Set(),
          violations: [],
          log: [],
        };
        vi.clearAllMocks();
        useUIStore.getState().resetChatStandby();
        openChats();
        backend(m);
        await hegel.stateful.runAsync(tc, machine, m, { stepCount: 60 });
      },
      { testCases: 300 }
    ),
  60_000
);

test("a gate chat is never asked to stand by", async () => {
  openChats();
  useUIStore.getState().resetChatStandby();
  vi.clearAllMocks();
  patch("chat-here", { gate: {} } as unknown as Partial<ChatSession>);

  await standBy("chat-here");

  expect(mocked.prewarmLocalChatSession).not.toHaveBeenCalled();
  expect(takeStandbyId("chat-here")).toBeUndefined();
});

test("a standby follows the latest launch when path lookups answer out of order", async () => {
  openChats();
  useUIStore.getState().resetChatStandby();
  vi.clearAllMocks();
  const lookups: Array<() => void> = [];
  mocked.getCurrentProjectPath.mockImplementation(
    () =>
      new Promise((resolve) =>
        lookups.push(() => resolve({ status: "ok", data: "/project" }))
      )
  );
  mocked.prewarmLocalChatSession.mockResolvedValue({
    status: "ok",
    data: true,
  });

  const first = standBy("chat-anywhere");
  patch("chat-anywhere", { selectedModelId: "model-b" });
  later();
  const second = standBy("chat-anywhere");
  lookups[1]();
  lookups[0]();
  await Promise.all([first, second]);

  const asked = mocked.prewarmLocalChatSession.mock.calls.map(([input]) => [
    input.backend_session_id,
    input.model_id,
  ]);
  const id =
    useUIStore.getState().connection.reserved["chat-anywhere"]?.backendSessionId;
  expect(asked).toEqual([[id, "model-b"]]);
});

test("a launch asked for again keeps its id; a changed one gets another", async () => {
  openChats();
  useUIStore.getState().resetChatStandby();
  vi.clearAllMocks();
  mocked.prewarmLocalChatSession.mockResolvedValue({
    status: "ok",
    data: true,
  });

  await standBy("chat-here");
  later();
  await standBy("chat-here");
  patch("chat-here", { selectedModelId: "model-b" });
  later();
  await standBy("chat-here");

  const ids = mocked.prewarmLocalChatSession.mock.calls.map(
    ([input]) => input.backend_session_id
  );
  expect(ids[1]).toBe(ids[0]);
  expect(ids[2]).not.toBe(ids[0]);
  expect(takeStandbyId("chat-here")).toBe(ids[2]);
});

test.each(["accepted", "declined", "rejected"] as const)(
  "a replacement that is %s retires the previous standby",
  async (outcome) => {
    openChats();
    useUIStore.getState().resetChatStandby();
    vi.clearAllMocks();
    let standing: string | undefined;
    const answers: Array<() => void> = [];
    mocked.prewarmLocalChatSession.mockImplementation(
      ({ backend_session_id: id, model_id: model }) =>
        new Promise((resolve, reject) => {
          answers.push(() => {
            if (model === "model-a" || outcome === "accepted") {
              standing = id;
              resolve({ status: "ok", data: true });
            } else if (outcome === "declined") {
              resolve({ status: "ok", data: false });
            } else {
              reject(new Error("Prewarm failed"));
            }
          });
        })
    );
    mocked.releaseLocalChatStandby.mockImplementation(async () => {
      standing = undefined;
      return { status: "ok", data: null };
    });

    const first = standBy("chat-here");
    answers[0]();
    await first;
    const previous = standing;
    expect(previous).toBeDefined();

    patch("chat-here", { selectedModelId: "model-b" });
    later();
    const replacement = standBy("chat-here");
    answers[1]();
    await replacement;

    const [launch] = mocked.prewarmLocalChatSession.mock.calls[1];
    expect(launch.model_id).toBe("model-b");
    expect(launch.backend_session_id).not.toBe(previous);
    expect(standing).toBe(
      outcome === "accepted" ? launch.backend_session_id : undefined
    );
    expect(takeStandbyId("chat-here")).toBe(standing);
  }
);

test("a stale prewarm decline leaves the newer standby reserved", async () => {
  openChats();
  useUIStore.getState().resetChatStandby();
  vi.clearAllMocks();
  let decline: () => void = () => {
    throw new Error("The first prewarm was not requested");
  };
  mocked.prewarmLocalChatSession
    .mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          decline = () => resolve({ status: "ok", data: false });
        })
    )
    .mockResolvedValueOnce({ status: "ok", data: true });

  const first = standBy("chat-here");
  patch("chat-here", { selectedModelId: "model-b" });
  later();
  await standBy("chat-here");
  decline();
  await first;

  const [latest] = mocked.prewarmLocalChatSession.mock.calls[1];
  expect(mocked.releaseLocalChatStandby).not.toHaveBeenCalled();
  expect(takeStandbyId("chat-here")).toBe(latest.backend_session_id);
});
