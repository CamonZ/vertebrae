import { afterEach, beforeEach, expect, vi } from "vitest";
import { useUIStore } from "../stores/uiStore";
import { commands } from "../bindings";
import { clearPersistedLocalChatSessions } from "../query/localChatPersistence";
import { useChatStore, type ChatMessage } from "../stores/chatStore";

const gate = { task_run_id: "run", step_id: "approval-id", step_name: "approve", execution_id: "exec", artifact: "approval" };
const current = useChatStore.getState;
const actions = current();

const resetRuntime = () => {
  useChatStore.setState(useChatStore.getInitialState());
};

function session(id: string | null) {
  const row = id && current().sessions[id];
  if (!row) throw new Error("Missing session " + String(id));
  return row;
}

const at = (n: number) => `2026-01-01T00:00:${String(n).padStart(2, "0")}Z`;
const user = (text: string, n = 1) => ({ kind: "user", text, timestamp: at(n) }) as const;
const question: ChatMessage = {
  kind: "user_question",
  requestId: "q",
  toolUseId: "ask",
  questions: [],
  originalQuestions: [],
  status: "pending",
  timestamp: at(5),
};

beforeEach(() => {
  vi.spyOn(commands, "discoverLocalChatChildSessions").mockResolvedValue({ status: "ok", data: [] });
  vi.spyOn(commands, "deleteLocalChatAnnotations").mockResolvedValue({ status: "ok", data: null });
  vi.spyOn(commands, "saveLocalChatSessionIndex").mockResolvedValue({ status: "ok", data: null });
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useUIStore.getState().forget();
  resetRuntime();
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.useRealTimers();
});

const line = (
  sequence: number,
  type: string,
  data: object,
  correlation: object = {},
  semantics = "snapshot",
  timestamp = at(sequence)
) =>
  JSON.stringify({
    version: 1,
    event_id: String(sequence),
    stream_id: "stream",
    sequence,
    timestamp,
    correlation: { session_id: "conv", thread_id: "conv", ...correlation },
    semantics,
    type,
    data,
  });
const text = (n: number, value: string) => line(n, "text", { text: value });
const input = (n: number, content: string) =>
  line(n, "turn_input", { thread_id: "conv", content, provenance: "human" });
const tool = (n: number) =>
  line(n, "tool_call", { tool_call_id: "tool", name: "Bash", input: { command: "pwd" } });
const page = (events: string[], cursor: string | null = null, key = "revision") => ({
  status: "ok" as const,
  data: { events, cache_key: key, next_cursor: cursor, has_more: cursor !== null },
});
const failure = (message: string) => ({ status: "error" as const, error: { message } });
const load = () => vi.spyOn(commands, "loadLocalChatSessionReplay");
const open = () => actions.openSession("Replay", "/repo/root");
function seed() {
  const id = open();
  actions.setProviderResumeId(id, "conv");
  actions.setSessionSpeedTier(id, "default");
  return id;
}

function reopen(id: string) {
  actions.closeSession(id);
  expect(open()).toBe(id);
  expect(current().activeSessionId).toBe(id);
  expect(session(id)).toMatchObject({ messages: [], providerReplay: { kind:"loading_initial" } });
}

const loaded = (id: string) => expect.poll(() => session(id).providerReplay?.kind).toBe("loaded");
function delayReplay() {
  let resolve!: (data: ReturnType<typeof page>) => void;
  const pending = new Promise<ReturnType<typeof page>>((done) => {
    resolve = done;
  });
  load().mockReturnValueOnce(pending);
  return async () => {
    resolve(page([text(1, "old")], null, "old"));
    await new Promise((done) => setTimeout(done, 0));
  };
}
async function replay(newest: string[], older?: string[]) {
  const id = seed();
  const request = load().mockResolvedValueOnce(page(newest, older ? "older" : null));
  if (older) request.mockResolvedValueOnce(page(older));
  reopen(id);
  await loaded(id);
  expect(request).toHaveBeenCalledTimes(1);
  return id;
}

export {
  actions,
  at,
  current,
  delayReplay,
  failure,
  gate,
  input,
  line,
  load,
  loaded,
  open,
  page,
  question,
  reopen,
  replay,
  resetRuntime,
  seed,
  session,
  text,
  tool,
  user,
};
