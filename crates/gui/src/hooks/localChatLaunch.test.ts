import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import type { CreateLocalChatSessionInput } from "../bindings";
import { optionalPhase, phaseOf } from "../chat/chatSession";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { useUIStore } from "../stores/uiStore";
import {
  newBackendSessionId,
  releaseStandby,
  sessionLaunchInput,
  standBy,
  takeStandbyId,
} from "./localChatLaunch";

const mocked = vi.hoisted(() => ({
  getCurrentProjectPath: vi.fn(),
  prewarmLocalChatSession: vi.fn(),
  releaseLocalChatStandby: vi.fn(),
}));

vi.mock("./useChatAssociation", () => ({
  associationRecordingTarget: () => ({ worktreePath: null, branch: null }),
}));
vi.mock("../bindings", () => ({ commands: mocked }));

const check = (cond: boolean, msg: string) => { if (!cond) throw new Error(msg); };
const CHATS = ["chat-here", "chat-anywhere"] as const;
const chatGen = gs.sampledFrom(["chat-anywhere", "chat-anywhere", "chat-here"]);
const MODELS = ["model-a", "model-b"] as const;
const launchOf = (input: CreateLocalChatSessionInput) => JSON.stringify({ ...input, initial_prompt: null });

interface Pending { chatId: string; run: () => void }
interface Machine {
  lookups: Pending[];
  commands: Pending[];
  acting: string;
  standing: Map<string, { id: string; launch: string }>;
  live: Set<string>;
  startsAhead: boolean;
  asked: Map<string, string>;
  created: Set<string>;
  closures: number;
  drafted: Set<string>;
  violations: string[];
  log: string[];
}

const chat = (id: string): ChatSession | undefined =>
  Object.entries(useChatStore.getState().sessions).find(([k]) => k === id)?.[1];

const patch = (id: string, change: Partial<ChatSession>) => {
  const existing = chat(id);
  if (existing) useChatStore.setState({ sessions: { ...useChatStore.getState().sessions, [id]: { ...existing, ...change } } });
};

const openChats = () => {
  useChatStore.setState({
    sessions: Object.fromEntries(
      CHATS.map((id) => [
        id,
        { id, harness: "claude", projectPath: id === "chat-here" ? "/project" : undefined, selectedModelId: MODELS[0], messages: [] } as unknown as ChatSession,
      ])
    ),
  });
};

const later = () => { vi.setSystemTime(Date.now() + 1); };
const flush = async () => { for (let i = 0; i < 20; i += 1) await Promise.resolve(); };
const answered = (m: Machine, chatId: string) => ![...m.lookups, ...m.commands].some((p) => p.chatId === chatId);

function backend(m: Machine) {
  mocked.getCurrentProjectPath.mockImplementation(
    () => new Promise((r) => { m.lookups.push({ chatId: m.acting, run: () => { r({ status: "ok", data: "/project" }); } }); })
  );
  mocked.prewarmLocalChatSession.mockImplementation((input: CreateLocalChatSessionInput) => {
    const { chat_session_id: chatId, backend_session_id: id } = input;
    if (chat(chatId)?.gate) m.violations.push(`${chatId} is a gate chat`);
    if (input.initial_prompt != null) m.violations.push("has a first turn");
    if (m.created.has(id)) m.violations.push(`${id} was already created`);
    const launch = launchOf(input);
    if ((m.asked.get(id) ?? launch) !== launch) m.violations.push(`${id} reused for second launch`);
    m.asked.set(id, launch);
    return new Promise((resolve) => {
      m.commands.push({
        chatId,
        run: () => {
          const stands = m.startsAhead && !m.live.has(id);
          if (stands) m.standing.set(chatId, { id, launch });
          else if (!m.startsAhead) m.drafted.delete(chatId);
          resolve({ status: "ok", data: stands });
        },
      });
    });
  });
  mocked.releaseLocalChatStandby.mockImplementation(
    (chatId: string) => new Promise((r) => { m.commands.push({ chatId, run: () => { m.standing.delete(chatId); r({ status: "ok", data: null }); } }); })
  );
}

function create(m: Machine, input: CreateLocalChatSessionInput): boolean {
  const id = input.backend_session_id;
  if (m.live.has(id)) m.violations.push(`${id} created while live`);
  const standby = m.standing.get(input.chat_session_id);
  m.standing.delete(input.chat_session_id);
  m.live.add(id);
  return standby?.id === id && standby.launch === launchOf(input);
}

const machine: hegel.stateful.StateMachine<Machine> = {
  rules: {
    async write(tc, m) {
      const id = tc.draw(chatGen);
      if (optionalPhase(chat(id))?.backend) return;
      patch(id, { selectedModelId: tc.draw(gs.sampledFrom([...MODELS])) });
      m.startsAhead = tc.draw(gs.integers({ maxValue: 4 })) > 0;
      m.drafted.add(id);
      m.log.push(`write ${id}`);
      later();
      m.acting = id;
      void standBy(id);
      await flush();
    },
    send(tc, m) {
      const id = tc.draw(chatGen);
      const session = chat(id);
      if (!session || phaseOf(session).backend) return Promise.resolve();
      const settled = answered(m, id);
      const standby = m.standing.get(id);
      later();
      const backendSessionId = takeStandbyId(id) ?? newBackendSessionId(id);
      patch(id, { backendSessionId });
      m.created.add(backendSessionId);
      const input = sessionLaunchInput(session, backendSessionId, "/project");
      const expects = settled && m.drafted.has(id) && standby?.launch === launchOf(input);
      m.drafted.delete(id);
      m.log.push(`send ${id}`);
      const closures = m.closures;
      m.commands.push({
        chatId: id,
        run: () => { if (!create(m, input) && expects && closures === m.closures) m.violations.push(`${id} sent without standby`); },
      });
      return Promise.resolve();
    },
    async leave(tc, m) {
      const id = tc.draw(chatGen);
      m.drafted.delete(id);
      m.log.push(`leave ${id}`);
      releaseStandby(id);
      await flush();
    },
    end(tc, m) {
      const id = tc.draw(chatGen);
      const bid = optionalPhase(chat(id))?.backend;
      if (!bid || !m.live.has(bid)) return Promise.resolve();
      m.live.delete(bid);
      patch(id, { backendSessionId: null });
      m.log.push(`end ${id}`);
      return Promise.resolve();
    },
    switchProject(tc, m) {
      if (tc.draw(gs.integers({ maxValue: 3 })) > 0) return Promise.resolve();
      m.standing.clear(); m.live.clear(); m.closures += 1; m.drafted.clear();
      useUIStore.getState().resetChatStandby();
      openChats();
      m.log.push("switch project");
      return Promise.resolve();
    },
    async answer(tc, m) {
      const which = tc.draw(gs.sampledFrom(["lookup", "command", "everything"]));
      if (which === "lookup" && m.lookups.length > 0) {
        m.lookups.splice(tc.draw(gs.integers({ maxValue: m.lookups.length - 1 })), 1).at(0)?.run();
      } else if (which === "command") {
        m.commands.shift()?.run();
      } else {
        for (let r = 0; r < 50 && m.lookups.length + m.commands.length > 0; r += 1) {
          m.lookups.shift()?.run(); m.commands.shift()?.run(); await flush();
        }
      }
      m.log.push(which);
      await flush();
    },
  },
  invariants: {
    contract: {
      alwaysCheck: true,
      check: (_tc, m) => { check(m.violations.length === 0, `${m.violations.at(0) ?? ""}\nafter: ${m.log.join(" → ")}`); },
    },
    nothingLeaksOrLags: {
      alwaysCheck: true,
      check: (_tc, m) => {
        const { reserved } = useUIStore.getState().connection;
        for (const [chatId, standby] of m.standing) {
          if (answered(m, chatId)) check(reserved[chatId]?.backendSessionId === standby.id, `${standby.id} leaked for ${chatId}`);
        }
        for (const chatId of m.drafted) {
          const s = chat(chatId);
          if (!answered(m, chatId) || !s) continue;
          const wanted = launchOf(sessionLaunchInput(s, reserved[chatId]?.backendSessionId ?? "", "/project"));
          check(m.standing.get(chatId)?.launch === wanted, `${chatId} has no standby`);
        }
      },
    },
  },
};

const resetStandby = () => { vi.clearAllMocks(); useUIStore.getState().resetChatStandby(); openChats(); };

beforeEach(() => { vi.useFakeTimers({ toFake: ["Date"] }); });
afterEach(() => { vi.useRealTimers(); });

test("a standby is asked for, taken once, and given up without leaking", () =>
  hegel.testAsync(
    async (tc) => {
      const m: Machine = {
        lookups: [], commands: [], standing: new Map(), live: new Set(),
        startsAhead: true, acting: CHATS[0], closures: 0, asked: new Map(),
        created: new Set(), drafted: new Set(), violations: [], log: [],
      };
      resetStandby();
      backend(m);
      await hegel.stateful.runAsync(tc, machine, m, { stepCount: 60 });
    },
    { testCases: 300 }
  ), 60_000);

test("gate chats skip standby; out-of-order lookups and stale declines keep the latest launch", async () => {
  resetStandby();
  patch("chat-here", { gate: {} } as unknown as Partial<ChatSession>);
  await standBy("chat-here");
  expect(mocked.prewarmLocalChatSession).not.toHaveBeenCalled();

  resetStandby();
  const lookups: Array<() => void> = [];
  mocked.getCurrentProjectPath.mockImplementation(
    () => new Promise((r) => { lookups.push(() => { r({ status: "ok", data: "/project" }); }); })
  );
  mocked.prewarmLocalChatSession.mockResolvedValue({ status: "ok", data: true });
  const p1 = standBy("chat-anywhere");
  patch("chat-anywhere", { selectedModelId: "model-b" });
  later();
  const p2 = standBy("chat-anywhere");
  lookups.at(1)?.();
  lookups.at(0)?.();
  await Promise.all([p1, p2]);
  expect((mocked.prewarmLocalChatSession.mock.calls as [CreateLocalChatSessionInput][]).map(([i]) => i.model_id)).toEqual(["model-b"]);

  resetStandby();
  let decline!: () => void;
  mocked.prewarmLocalChatSession
    .mockImplementationOnce(() => new Promise((r) => { decline = () => { r({ status: "ok", data: false }); }; }))
    .mockResolvedValueOnce({ status: "ok", data: true });
  const stale = standBy("chat-here");
  patch("chat-here", { selectedModelId: "model-b" });
  later();
  await standBy("chat-here");
  decline();
  await stale;
  const latest = (mocked.prewarmLocalChatSession.mock.calls as [CreateLocalChatSessionInput][]).at(1)?.[0];
  expect(mocked.releaseLocalChatStandby).not.toHaveBeenCalled();
  expect(takeStandbyId("chat-here")).toBe(latest?.backend_session_id);
});

test.each(["accepted", "declined", "rejected"] as const)(
  "a replacement that is %s retires the previous standby",
  async (outcome) => {
    resetStandby();
    let standing: string | undefined;
    const answers: Array<() => void> = [];
    mocked.prewarmLocalChatSession.mockImplementation(
      ({ backend_session_id: id, model_id: model }: CreateLocalChatSessionInput) =>
        new Promise((resolve, reject) => {
          answers.push(() => {
            if (model === "model-a" || outcome === "accepted") { standing = id; resolve({ status: "ok", data: true }); }
            else if (outcome === "declined") resolve({ status: "ok", data: false });
            else reject(new Error("Prewarm failed"));
          });
        })
    );
    mocked.releaseLocalChatStandby.mockImplementation(() => { standing = undefined; return Promise.resolve({ status: "ok", data: null }); });

    const first = standBy("chat-here");
    answers.at(0)?.();
    await first;
    const prev = standing;
    expect(prev).toBeDefined();
    patch("chat-here", { selectedModelId: "model-b" });
    later();
    const second = standBy("chat-here");
    answers.at(1)?.();
    await second;

    const launch = (mocked.prewarmLocalChatSession.mock.calls as [CreateLocalChatSessionInput][]).at(1)?.[0];
    expect(launch?.model_id).toBe("model-b");
    expect(launch?.backend_session_id).not.toBe(prev);
    expect(standing).toBe(outcome === "accepted" ? launch?.backend_session_id : undefined);
    expect(takeStandbyId("chat-here")).toBe(standing);
  }
);

test("sessionLaunchInput forwards explicit project_id from gate binding", () => {
  const gateSession = {
    id: "chat-gate", harness: "claude", projectPath: "/project-a", messages: [],
    gate: { task_run_id: "run-1", execution_id: "exec-1", step_id: "step-1", step_name: "approve", artifact: "approval", project_id: "proj-a-id" },
    gateStatus: { phase: "drafting", attempt: 1, waitingExecutionId: "exec-1" },
  } as unknown as ChatSession;

  const input = sessionLaunchInput(gateSession, "backend-1", "/project-a");
  expect(input.project_id).toBe("proj-a-id");
  expect(input.gate?.project_id).toBe("proj-a-id");
});
