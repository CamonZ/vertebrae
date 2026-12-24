import { act, renderHook } from "@testing-library/react";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { beforeEach, expect, it, vi } from "vitest";
import type { AssociationEntity, Level, LocalChatSessionIndexEntry, SaveLocalChatSessionIndexInput, StepExecution, TaskRun } from "../bindings";
import { clearPersistedLocalChatSessions, persistLocalChatSession, retryCatalogSave } from "../query/localChatPersistence";
import { queryClient } from "../query/queryClient";
import { queryKeys } from "../query/queryKeys";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { required } from "../test/required";
import type { HumanInputGateContext } from "../utils/humanInputGate";
import { correctChatAssociation, readRecord, useChatAssociationDriver } from "./useChatAssociation";
import { resolveGateInChat } from "./useGateChat";
import { syncGateChatsForRun } from "./useGateChatSync";

const mocks = vi.hoisted(() => ({
  getCurrentProjectPath: vi.fn(),
  createLocalChatSession: vi.fn(),
  getHumanInputDraft: vi.fn(),
  getSupportedLocalChatHarnesses: vi.fn(),
  getTask: vi.fn(),
  getTaskRunTrace: vi.fn(),
  inferLocalChatSessionTitle: vi.fn(),
  loadLocalChatQueues: vi.fn(),
  loadLocalChatSessionIndex: vi.fn(),
  resolveChatAssociation: vi.fn(),
  resolveChatAssociationEntity: vi.fn(),
  saveLocalChatSessionIndex: vi.fn(),
  setLocalChatRecordingWorktree: vi.fn(),
}));

vi.mock("../bindings", () => ({ commands: mocks, events: {} }));

const LEVELS = gs.sampledFrom<Level>(["epic", "ticket", "task"]);
const inferred: AssociationEntity = { id: "inferred", title: "Inferred", level: "epic" };
const chosen: AssociationEntity = { id: "chosen", title: "Chosen", level: "task" };
const draft = { execution_id: "exec-1", values: {}, missing: ["reason"], invalid: [], complete: false };

const run = { id: "run-1", task_id: "owner", project_id: "", status: "waiting", latest_step_execution_id: "exec-1" } as TaskRun;
const execution = { id: "exec-1", task_run_id: "run-1", step_id: "approval-id", step_name: "approve", step_type: "human_input", config: {} } as StepExecution;
const gate: HumanInputGateContext = {
  run,
  execution,
  stepName: "approve",
  question: "Ship it?",
  outputSchema: null,
  artifact: "approval",
  attempt: 1,
};

const association = (id: string) => readRecord(lookupChat(id)?.association);
const resolve = async () => required(await resolveGateInChat(gate));

function fakeChatIndexOnDisk() {
  const disk = new Map<string, LocalChatSessionIndexEntry>();

  mocks.saveLocalChatSessionIndex.mockImplementation(({ sessions, deletedIds }: SaveLocalChatSessionIndexInput) => {
    for (const session of sessions) disk.set(session.id, structuredClone(session));
    for (const id of deletedIds ?? []) disk.delete(id);
    return Promise.resolve({ status: "ok", data: null });
  });
  mocks.loadLocalChatSessionIndex.mockImplementation(() => Promise.resolve({ status: "ok", data: structuredClone([...disk.values()]) }));
  mocks.loadLocalChatQueues.mockResolvedValue({ status: "ok", data: [] });
}

async function restartApp() {
  await retryCatalogSave();
  queryClient.removeQueries({ queryKey: queryKeys.localChatSessions });
  useChatStore.setState(useChatStore.getInitialState());
}

function resetWorld() {
  vi.clearAllMocks();
  localStorage.clear();
  clearPersistedLocalChatSessions();
  queryClient.clear();
  useChatStore.setState(useChatStore.getInitialState());

  fakeChatIndexOnDisk();
  mocks.getCurrentProjectPath.mockResolvedValue({ status: "ok", data: "/repo" });
  mocks.createLocalChatSession.mockResolvedValue({ status: "ok" });
  mocks.getHumanInputDraft.mockResolvedValue({ status: "ok", data: draft });
  mocks.getSupportedLocalChatHarnesses.mockResolvedValue({ status: "error", error: "unused" });
  mocks.getTaskRunTrace.mockResolvedValue({ status: "ok", data: { task_runs: [run], step_executions: [execution] } });
  mocks.inferLocalChatSessionTitle.mockResolvedValue({ status: "error", error: "unused" });
  mocks.setLocalChatRecordingWorktree.mockResolvedValue({ status: "ok", data: null });
  mocks.resolveChatAssociationEntity.mockResolvedValue({ status: "ok", data: chosen });
  mocks.resolveChatAssociation.mockResolvedValue({
    status: "ok",
    data: {
      selection: { kind: "entity", ...inferred },
      worktree: null,
      worktrees: [],
      create_worktree: false,
      create_ticket: false,
      diagnostic: null,
    },
  });
}

beforeEach(() => {
  resetWorld();
  vi.spyOn(console, "info").mockImplementation(() => undefined);
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
});

const ACTIONS = ["mention", "correct", "unlink", "reopen", "restart", "duplicate", "recover", "sync", "permission"] as const;

interface Expected {
  entity: AssociationEntity | null;
  userOwned: boolean;
  permission: "default" | "bypassPermissions";
}

function detach(id: string) {
  const store = useChatStore.getState();
  store.setSessionLifecycle(id, "idle");
  store.setBackendSessionId(id, null);
}

type Perform = (id: string, step: number, expected: Expected, owner: AssociationEntity) => Promise<string>;

const returnToOwner = (expected: Expected, owner: AssociationEntity) => {
  if (!expected.userOwned) expected.entity = owner;
};

const perform: Record<(typeof ACTIONS)[number], Perform> = {
  mention: (id, step) => {
    const timestamp = new Date((step + 1) * 1000).toISOString();
    useChatStore.getState().addMessage(id, { kind: "user", text: "Work on inferred", timestamp });
    return Promise.resolve(id);
  },
  correct: async (id, _step, expected) => {
    await correctChatAssociation(id, chosen.id);
    Object.assign(expected, { entity: chosen, userOwned: true });
    return id;
  },
  unlink: async (id, _step, expected) => {
    await correctChatAssociation(id, "");
    Object.assign(expected, { entity: null, userOwned: true });
    return id;
  },
  permission: (id, _step, expected) => {
    useChatStore.getState().setSessionPermissionMode(id, "default");
    expected.permission = "default";
    return Promise.resolve(id);
  },
  sync: async (id, _step, expected, owner) => {
    await syncGateChatsForRun(run.id, null);
    returnToOwner(expected, owner);
    return id;
  },
  reopen: (_id, _step, expected, owner) => {
    useChatStore.setState(useChatStore.getInitialState());
    returnToOwner(expected, owner);
    return resolve();
  },
  restart: async (_id, _step, expected, owner) => {
    await restartApp();
    returnToOwner(expected, owner);
    return resolve();
  },
  duplicate: async (id) => {
    const stale = {
      ...required(lookupChat(id)),
      id: "stale-duplicate",
      backendSessionId: null,
      providerResumeId: "stale-thread",
      association: { ...readRecord(null), ticketId: "stale" },
      createdAt: "1960-01-01T00:00:00.000Z",
      updatedAt: "1960-01-01T00:00:00.000Z",
    };
    await persistLocalChatSession(stale);
    return id;
  },
  recover: (id, _step, expected, owner) => {
    detach(id);
    returnToOwner(expected, owner);
    return resolve();
  },
};

function expectState(id: string, expected: Expected) {
  const record = association(id);

  expect(record.ticketId).toBe(expected.entity?.id ?? null);
  expect(record.entitySource).toBe(expected.userOwned ? "user" : "run");
  if (expected.entity) expect(record.entityLevel).toBe(expected.entity.level);
  expect(lookupChat(id)?.permissionMode).toBe(expected.permission);
}

function captureKickoff() {
  const kickoff: { record?: ReturnType<typeof readRecord> } = {};

  mocks.createLocalChatSession.mockImplementationOnce(({ chat_session_id }: { chat_session_id: string }) => {
    kickoff.record = association(chat_session_id);
    return Promise.resolve({ status: "ok" });
  });
  return kickoff;
}

it("a gate chat keeps the run's entity until the user changes it, and then keeps the user's choice", async () => {
  await hegel.testAsync(async (tc) => {
    resetWorld();
    const owner: AssociationEntity = { id: run.task_id, title: "Owner", level: tc.draw(LEVELS) };
    const lookupFails = tc.draw(gs.booleans());
    const actions = tc.draw(gs.arrays(gs.sampledFrom(ACTIONS), { maxSize: 12 }));

    if (lookupFails) mocks.getTask.mockResolvedValueOnce({ status: "error", error: { message: "offline" } });
    mocks.getTask.mockResolvedValue({ status: "ok", data: owner });

    const kickoff = captureKickoff();
    let id = await resolve();
    const expected: Expected = { entity: lookupFails ? null : owner, userOwned: false, permission: "bypassPermissions" };
    expect(kickoff.record).toMatchObject(
      lookupFails ? { ticketId: null, entitySource: "run" } : { ticketId: owner.id, entityLevel: owner.level, entitySource: "run" }
    );

    const driver = renderHook(({ chat }) => { useChatAssociationDriver(chat); }, { initialProps: { chat: id } });
    try {
      for (const [step, action] of actions.entries()) {
        await act(async () => { id = await perform[action](id, step, expected, owner); });
        driver.rerender({ chat: id });
        await act(() => Promise.resolve());

        expectState(id, expected);
      }
    } finally {
      driver.unmount();
    }
  }, { testCases: 100 });
}, 30_000);

it("fills in the entity of a gate chat saved without one, and leaves an inferred entity alone", async () => {
  mocks.getTask.mockResolvedValue({ status: "ok", data: { id: run.task_id, title: "Owner", level: "epic" } });
  const id = await resolve();
  const store = useChatStore.getState();

  store.setSessionAssociation(id, null);
  await syncGateChatsForRun(run.id, null);
  expect(association(id)).toMatchObject({ ticketId: run.task_id, entityLevel: "epic", entitySource: "run" });

  const legacy = { ...readRecord(null), ticketId: inferred.id, ticketTitle: inferred.title, entityLevel: inferred.level };
  store.setSessionAssociation(id, legacy);
  await syncGateChatsForRun(run.id, null);
  expect(association(id)).toEqual(legacy);
});
