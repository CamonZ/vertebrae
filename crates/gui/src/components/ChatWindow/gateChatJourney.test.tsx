import { beforeEach, expect, it, vi } from "vitest";
import type { CreateLocalChatSessionInput, GateDraft, StepExecution, TaskRun } from "../../bindings";
import { useGateChatSync } from "../../hooks/useGateChatSync";
import { queryClient } from "../../query";
import { clearPersistedLocalChatSessions } from "../../query/localChatPersistence";
import { useChatStore } from "../../stores/chatStore";
import { required } from "../../test/required";
import {
  act,
  createMockStepExecution,
  createMockTaskRun,
  fireEvent,
  render,
  screen,
  testProjectScope,
  waitFor,
} from "../../test/test-utils";
import { GATE_CHAT_KICKOFF } from "../../utils/gateChat";
import { resolveHumanInputGate } from "../../utils/humanInputGate";
import { useLocalChatDefaultsStore } from "../../utils/localChatDefaults";
import { ChatWindow } from "./ChatWindow";
import { HumanInputGate } from "./run/HumanInputGate";

/**
 * A gate chat from Resolve until its run ends, with only the daemon replaced.
 * Answers, rejections and run changes happen outside the app: the pane learns
 * of them from an event and then reads the daemon again.
 */
const daemon = vi.hoisted(() => ({
  run: {} as TaskRun,
  executions: [] as StepExecution[],
  drafts: new Map<string, GateDraft>(),
  chats: [] as CreateLocalChatSessionInput[],
  evaluated: [] as string[],
  handlers: new Map<string, Set<(event: { payload: unknown }) => void>>(),
}));

vi.mock("../../bindings", async (importOriginal) => {
  const { withBuiltinProviders } = await import("../../test/localChatCatalog");
  const { createMockTask } = await import("../../test/test-utils");
  const ok = (data: unknown) => Promise.resolve({ status: "ok", data });
  const harness = (kind: "claude" | "codex") => ({
    harness: kind, label: kind, available: true, unavailable_reason: null, default_model_id: null, models: [],
  });
  const catalog = withBuiltinProviders({ default_harness: "claude", harnesses: [harness("claude"), harness("codex")] });
  const field = (name: string, type: string, question: string) => ({
    name, type, question, required: true, value_type: type, choices: null, multiple: false, format: null,
  });
  const answers: Record<string, (...args: never[]) => Promise<unknown>> = {
    getCurrentProjectPath: () => ok("/repo"),
    getProjects: () => ok([{ slug: "repo", project_id: testProjectScope.project_id, path: "/repo" }]),
    getSupportedLocalChatHarnesses: () => ok(catalog),
    getTask: (id: string) => ok(createMockTask({ id })),
    loadLocalChatSessionIndex: () => ok([]),
    loadLocalChatQueues: () => ok([]),
    inferLocalChatSessionTitle: () => Promise.resolve({ status: "error", error: "unused" }),
    humanInputGateFields: () =>
      Promise.resolve([field("approved", "boolean", "Should it ship?"), field("reason", "string", "Why?")]),
    getHumanInputDraft: (id: string) => ok(daemon.drafts.get(id) ?? null),
    getTaskRunTrace: () =>
      ok({ root_task_run_id: daemon.run.id, task_runs: [daemon.run], step_executions: daemon.executions }),
    createLocalChatSession: (input: CreateLocalChatSessionInput) => {
      daemon.chats.push(input);
      return ok(null);
    },
    refreshLocalChatSessionGate: (_: string, gate: { execution_id: string }) => {
      daemon.evaluated.push(gate.execution_id);
      return ok(true);
    },
  };
  return {
    ...(await importOriginal<typeof import("../../bindings")>()),
    commands: new Proxy({}, { get: (_, name: string) => answers[name] ?? (() => ok(null)) }),
    events: new Proxy({}, {
      get: (_, name: string) => ({
        listen: (handler: (event: { payload: unknown }) => void) => {
          const handlers = daemon.handlers.get(name) ?? new Set();
          daemon.handlers.set(name, handlers.add(handler));
          return Promise.resolve(() => handlers.delete(handler));
        },
      }),
    }),
  };
});

const at = (second: number) => new Date(Date.UTC(2026, 11, 28, 12, 0, second)).toISOString();

const attempt = (id: string, second: number, overrides: Partial<StepExecution> = {}) =>
  createMockStepExecution({
    id, task_run_id: "run-1", step_id: "approve-id", step_name: "approve", step_type: "human_input",
    started_at: at(second), completed_at: null, output: null, handoff: null,
    config: { question: "Approve?", artifact: "approval", output_schema: { type: "object" } },
    ...overrides,
  });

const draftOf = (id: string, values: GateDraft["values"], second: number): GateDraft => {
  const missing = ["approved", "reason"].filter((name) => !(name in (values as object)));
  return { execution_id: id, values, missing, invalid: [], complete: missing.length === 0, updated_at: at(second) };
};

/** Store `values` as an execution's draft, as `vtb gate set` does. */
function record(id: string, values: GateDraft["values"], second: number) {
  const draft = draftOf(id, values, second);
  daemon.drafts.set(id, draft);
  daemon.executions = daemon.executions.map((execution) =>
    execution.id === id
      ? { ...execution, draft: { execution_id: id, complete: draft.complete, updated_at: at(second) } }
      : execution
  );
}

function announce(name: "taskRunChangedEvent" | "stepExecutionChangedEvent") {
  const handlers = daemon.handlers.get(name);
  if (!handlers?.size) throw new Error(`Nothing listens to ${name}`);
  act(() => {
    for (const handler of [...handlers]) handler({ payload: { scope: testProjectScope, task_run_id: "run-1" } });
  });
}

function Journey() {
  useGateChatSync();
  const active = useChatStore((state) => state.activeSessionId);
  const gate = required(resolveHumanInputGate(daemon.run, daemon.executions));
  return active ? <ChatWindow sessionId={active} /> : <HumanInputGate context={gate} />;
}

const progress = () =>
  Object.fromEntries<string | undefined>(screen.queryAllByTestId("gate-draft-field").map((row) => [row.dataset.field ?? "", row.dataset.state]));
const userRows = () => document.querySelectorAll(".evrow--user:not(.is-prompt):not(.is-system)");
const endTurn = () => {
  act(() => {
    const { activeSessionId, setSessionLifecycle } = useChatStore.getState();
    setSessionLifecycle(required(activeSessionId), "idle");
  });
};

/** Click Resolve and wait for the gate chat to show both open questions. */
async function resolve() {
  render(<Journey />);
  fireEvent.click(screen.getByTestId("human-input-gate-resolve"));
  expect(await screen.findByText("Drafting")).toBeInTheDocument();
  await waitFor(() => { expect(progress()).toEqual({ approved: "missing", reason: "missing" }); });
  await waitFor(() => { expect(daemon.chats).toHaveLength(1); });
  endTurn();
}

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn();
  localStorage.clear();
  clearPersistedLocalChatSessions();
  queryClient.clear();
  useChatStore.setState(useChatStore.getInitialState());
  useLocalChatDefaultsStore.setState({ defaults: {}, defaultProvider: null });
  daemon.handlers.clear();
  daemon.drafts.clear();
  daemon.chats = [];
  daemon.evaluated = [];
  daemon.run = createMockTaskRun({
    id: "run-1", project_id: testProjectScope.project_id, status: "waiting", latest_step_execution_id: "gate-1",
  });
  daemon.executions = [attempt("gate-1", 0)];
  record("gate-1", {}, 0);
});

it.each([
  { harness: "claude", provider: "anthropic" },
  { harness: "codex", provider: "openai" },
] as const)("shows each answer recorded for a $harness gate chat until the run completes", async ({ harness, provider }) => {
  useLocalChatDefaultsStore.setState({ defaultProvider: { id: provider, harness } });
  await resolve();
  expect(daemon.chats).toMatchObject([
    { harness, provider_id: provider, initial_prompt: GATE_CHAT_KICKOFF, gate: { execution_id: "gate-1", draftable: true } },
  ]);
  expect(userRows()).toHaveLength(0);

  record("gate-1", { approved: true }, 1);
  announce("stepExecutionChangedEvent");
  await waitFor(() => { expect(progress()).toEqual({ approved: "answered", reason: "missing" }); });

  record("gate-1", { approved: true, reason: "The rollback plan is attached." }, 2);
  announce("stepExecutionChangedEvent");
  await waitFor(() => { expect(progress()).toEqual({ approved: "answered", reason: "answered" }); });
  expect(screen.getByText("The rollback plan is attached.")).toBeInTheDocument();

  daemon.run = { ...daemon.run, status: "completed" };
  announce("taskRunChangedEvent");
  expect(await screen.findByText("Gate closed")).toBeInTheDocument();
  expect(progress()).toEqual({});
});

it("closes the gate chat when its run is stopped", async () => {
  await resolve();

  daemon.run = { ...daemon.run, status: "stopped" };
  announce("taskRunChangedEvent");

  expect(await screen.findByText("Gate closed")).toBeInTheDocument();
  expect(screen.queryByText("Drafting")).not.toBeInTheDocument();
});

it("keeps the rejected answers in the same chat for the next attempt", async () => {
  await resolve();
  const chat = useChatStore.getState().activeSessionId;
  const rejected = { approved: false, reason: "The rollback plan is missing." };
  record("gate-1", rejected, 1);

  daemon.executions = [
    ...daemon.executions.map((execution) => ({ ...execution, completed_at: at(2) })),
    attempt("gate-2", 3, { handoff: JSON.stringify({ reasons: rejected.reason }) }),
  ];
  record("gate-2", rejected, 3);
  daemon.run = { ...daemon.run, latest_step_execution_id: "gate-2" };
  announce("stepExecutionChangedEvent");

  expect(await screen.findByText("Rejected · attempt 2")).toBeInTheDocument();
  await waitFor(() => { expect(progress()).toEqual({ approved: "answered", reason: "answered" }); });
  await waitFor(() => { expect(daemon.evaluated).toEqual(["gate-2"]); });

  endTurn();
  announce("stepExecutionChangedEvent");
  await waitFor(() => {
    expect(screen.getByTestId("local-chat-composer")).toHaveAttribute("placeholder", "Type a message...");
  });
  expect(useChatStore.getState().activeSessionId).toBe(chat);
  expect(daemon.chats).toHaveLength(1);
  expect(daemon.evaluated).toEqual(["gate-2"]);
  expect(userRows()).toHaveLength(0);
});
