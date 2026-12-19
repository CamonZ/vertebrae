import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { commands, type AssociationResult, type JsonValue } from "../bindings";
import { useChatStore, type ChatMessage, type ChatSession } from "../stores/chatStore";
import { getProjectScopeGeneration } from "../stores/projectSelection";
import { noteRecordingTarget, readRecord, useChatAssociation, useChatAssociationDriver } from "./useChatAssociation";

const mocks = vi.hoisted(() => ({
  syntax: vi.fn(),
  resolve: vi.fn<typeof commands.resolveChatAssociation>(),
  resolveEntity: vi.fn<typeof commands.resolveChatAssociationEntity>(),
  getCurrentProjectPath: vi.fn<typeof commands.getCurrentProjectPath>(),
  setTarget: vi.fn<typeof commands.setLocalChatRecordingWorktree>(),
}));
vi.mock("../components/thread/toolActivity/useActivities", () => ({ associationSyntax: mocks.syntax }));
vi.mock("../bindings", () => ({
  commands: {
    resolveChatAssociation: mocks.resolve,
    resolveChatAssociationEntity: mocks.resolveEntity,
    getCurrentProjectPath: mocks.getCurrentProjectPath,
    setLocalChatRecordingWorktree: mocks.setTarget,
  },
}));
vi.mock("../stores/projectSelection", () => ({ getProjectScopeGeneration: vi.fn(() => 0) }));
const TICKET = { id: "f6f6bf5e-2ca1-4e50-bcfa-9e08944eaa78", title: "Retry", level: "ticket" as const };
const UNCACHED = { id: "f17de40f-4496-4d22-8edf-9c2192f4e860", title: "Explicit intents", level: "task" as const };
vi.mock("../utils/chatAssociation/candidates", () => ({ cachedAssociationCandidates: () => [TICKET] }));

const { syntax, resolve, resolveEntity, setTarget } = mocks;

const useDriven = (id: string) => { useChatAssociationDriver(id); return useChatAssociation(id); };
const at = (n: number) => `2026-01-01T00:00:${String(n).padStart(2, "0")}Z`;
const user = (text: string, n: number): ChatMessage => ({ kind: "user", text, timestamp: at(n) });
const tool = (input: string, n: number): ChatMessage => ({ kind: "tool_call", toolName: "Bash", toolId: `t${String(n)}`, input, timestamp: at(n) });
const toolResult = (result: string, n: number): ChatMessage => ({ kind: "tool_result", toolId: `t${String(n)}`, result, isError: false, timestamp: at(n) });
const main = { path: "/p", branch: "master" };
const created = { path: "/p/.claude/worktrees/f6f6bf5e-codex-retry-status", branch: "worktree-f6f6bf5e-codex-retry-status" };
const scratch = { path: "/p/../scratch", branch: "experiment/retry" };
const SELECT: Partial<AssociationResult> = { selection: { kind: "entity", ...TICKET } };

const okResult = (data: Partial<AssociationResult> = {}): { status: "ok"; data: AssociationResult } => ({
  status: "ok",
  data: { selection: { kind: "keep" }, worktree: null, worktrees: [], create_worktree: false, create_ticket: false, diagnostic: null, ...data },
});
const reply = (data: Partial<AssociationResult> = {}) => resolve.mockResolvedValueOnce(okResult(data));
const deferred = <T,>() => {
  let resolveFn!: (v: T) => void;
  const promise = new Promise<T>((r) => { resolveFn = r; });
  return { promise, resolve: resolveFn };
};
const bound = (extra: Record<string, unknown> = {}) => ({
  ticketId: TICKET.id, ticketTitle: TICKET.title, worktreePath: created.path, branch: created.branch,
  lastProcessedAt: null, processedAtCount: 0, awaitingWorktree: null, recentWorktrees: [], ...extra,
});
const getSession = (id = "s1"): ChatSession | undefined => useChatStore.getState().sessions[id];

function patchSession(id: string, value: Partial<ChatSession>) {
  useChatStore.setState((s) => {
    const existing: ChatSession | undefined = Object.prototype.hasOwnProperty.call(s.sessions, id) ? s.sessions[id] : undefined;
    return existing ? { sessions: { ...s.sessions, [id]: { ...existing, ...value } } } : s;
  });
}

function seed(messages: ChatMessage[], association: unknown = null, runtime: Partial<ChatSession> = {}) {
  const base = { id: "s1", label: "s1", harness: "claude", status: "open", projectPath: "/p", messages, association: association as JsonValue, backendSessionId: null, ...runtime } as ChatSession;
  useChatStore.setState({
    sessions: { s1: base },
    setSessionAssociation: (id: string, value: unknown) => { patchSession(id, { association: value as JsonValue }); },
    setSessionAssociationDiagnostic: (id: string, value: string | null) => { patchSession(id, { associationDiagnostic: value }); },
  });
}
const setRuntime = (value: Partial<ChatSession>) => { act(() => { patchSession("s1", value); }); };
const push = (message: ChatMessage) => { act(() => { const s = getSession("s1"); if (s) patchSession("s1", { messages: [...s.messages, message] }); }); };

describe("useChatAssociation", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resolve.mockReset();
    resolveEntity.mockResolvedValue({ status: "ok", data: TICKET });
    vi.mocked(getProjectScopeGeneration).mockReturnValue(0);
    setTarget.mockResolvedValue({ status: "ok", data: null });
    mocks.getCurrentProjectPath.mockResolvedValue({ status: "ok", data: "/p" });
  });

  it("ignores inline discussions and attaches pre-touched or requested worktrees", async () => {
    seed([user(`Look at ${TICKET.id}`, 1)], null, { discussion: { parentChatId: "main", reviewThreadId: "t", worktreePath: null } });
    const disc = renderHook(() => useDriven("s1"));
    await act(() => disc.result.current.correct(TICKET.id));
    expect(resolve).not.toHaveBeenCalled();
    expect(getSession()?.association).toBeNull();
    disc.unmount();

    reply({ worktrees: [created] });
    seed([tool(`ls ${created.path}`, 1)]);
    const pre = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(pre.result.current.record.recentWorktrees).toEqual([created]); });
    reply(SELECT);
    push(user("implement f6f6bf5e", 2));
    await waitFor(() => { expect(pre.result.current.record.worktreePath).toBe(created.path); });
    pre.unmount();
  });

  it.each([false, true])("binds the worktree a requested creation reveals (default: %s)", async (hasDefault) => {
    reply({ ...SELECT, create_worktree: true, worktrees: [main] });
    seed(
      [user(`Check ${TICKET.id} and create a worktree`, 1)],
      hasDefault ? bound({ ticketId: null, ticketTitle: null, worktreePath: main.path, branch: main.branch, defaultWorktree: true }) : null
    );
    const { result } = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(result.current.record.ticketId).toBe(TICKET.id); });
    expect(resolve.mock.calls.at(0)?.at(0)).toMatchObject({ entity: null, worktree_path: null, candidate_project_root: "/p" });

    reply({ worktrees: [main] });
    push(tool("vtb show f6f6bf5e", 2));
    await waitFor(() => { expect(resolve).toHaveBeenCalledTimes(2); });
    expect(result.current.record.worktreePath).toBe(hasDefault ? main.path : null);

    reply({ worktrees: [created] });
    push(toolResult(`Created worktree at ${created.path}`, 3));
    await waitFor(() => { expect(result.current.record.worktreePath).toBe(created.path); });
    expect(result.current.record.awaitingWorktree).toBeNull();

    reply({});
    push(user("implement it", 4));
    push(tool(`cat ${created.path}/a.rs`, 5));
    await waitFor(() => { expect(result.current.record.lastProcessedAt).toBe(at(5)); });
    expect(resolve).toHaveBeenCalledTimes(4);
  });

  it("handles diagnostics, throws, ambiguous worktrees, and same-timestamp reload idempotency", async () => {
    reply({ diagnostic: "Timed out." });
    seed([user("implement f6f6bf5e", 1)]);
    const { result, unmount } = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(result.current.diagnostic).toBe("Timed out."); });
    reply({ ...SELECT, create_worktree: true, worktrees: [main] });
    push(user("implement f6f6bf5e in a new worktree", 2));
    await waitFor(() => { expect(result.current.record.ticketId).toBe(TICKET.id); });
    reply({ worktrees: [created, { path: "/other/f6f6bf5e", branch: "f6f6bf5e" }] });
    push(tool("git worktree list", 3));
    await waitFor(() => { expect(result.current.record.lastProcessedAt).toBe(at(3)); });
    expect(result.current.record.worktreePath).toBeNull();
    unmount();

    resolve.mockReset();
    reply({});
    reply({ worktrees: [created] });
    seed([tool("ls /p", 1), tool(`ls ${created.path}`, 1)]);
    const first = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(first.result.current.record.processedAtCount).toBe(2); });
    first.unmount();
    const again = renderHook(() => useDriven("s1"));
    await act(async () => { await Promise.resolve(); });
    expect(resolve).toHaveBeenCalledTimes(2);
    expect(again.result.current.record.recentWorktrees).toEqual([created]);
  });

  it.each(["user", "root", "generation"] as const)("drops a late response when %s changes", async (change) => {
    const pending = deferred<Awaited<ReturnType<typeof commands.resolveChatAssociation>>>();
    resolve.mockReturnValueOnce(pending.promise);
    seed([user("implement f6f6bf5e", 1)]);
    const { result } = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(resolve).toHaveBeenCalledTimes(1); });
    reply({});
    if (change === "user") { push(user("never mind", 2)); reply({}); }
    else if (change === "generation") vi.mocked(getProjectScopeGeneration).mockReturnValue(1);
    else setRuntime({ projectPath: "/other" });
    await act(async () => { pending.resolve(okResult(SELECT)); await Promise.resolve(); });
    await waitFor(() => { expect(resolve).toHaveBeenCalledTimes(change === "user" ? 3 : 2); });
    expect(result.current.record.ticketId).toBeNull();
  });

  it("syncs recording targets on change, holds while starting, and drops stale runtime errors", async () => {
    noteRecordingTarget("rt-1", null);
    reply({ worktrees: [created] });
    seed([], bound({ worktreePath: null, branch: null }), { backendSessionId: "rt-1", lifecycle: "idle" });
    const { unmount } = renderHook(() => useDriven("s1"));
    await act(async () => { await Promise.resolve(); });
    expect(setTarget).not.toHaveBeenCalled();
    push(tool(`ls ${created.path}`, 1));
    await waitFor(() => { expect(setTarget).toHaveBeenCalledWith("rt-1", created.path, created.branch); });
    act(() => { useChatStore.getState().setSessionAssociation("s1", { ...bound(), branch: "new-branch" }); });
    await waitFor(() => { expect(setTarget).toHaveBeenCalledWith("rt-1", created.path, "new-branch"); });
    unmount();

    setTarget.mockClear();
    seed([], bound(), { backendSessionId: "rt-2", lifecycle: "starting" });
    const h2 = renderHook(() => useDriven("s1"));
    await act(async () => { await Promise.resolve(); });
    expect(setTarget).not.toHaveBeenCalled();
    setRuntime({ lifecycle: "idle" });
    await waitFor(() => { expect(setTarget).toHaveBeenCalledWith("rt-2", created.path, created.branch); });
    h2.unmount();

    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    const late = deferred<Awaited<ReturnType<typeof commands.setLocalChatRecordingWorktree>>>();
    setTarget.mockReturnValueOnce(late.promise);
    seed([], bound(), { backendSessionId: "rt-3", lifecycle: "idle" });
    renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(setTarget).toHaveBeenCalledTimes(2); });
    setRuntime({ backendSessionId: null, lifecycle: "closed" });
    await act(async () => { late.resolve({ status: "error", error: { message: "gone" } as never }); await Promise.resolve(); });
    expect(warn).not.toHaveBeenCalled();
  });

  it("handles explicit ties, rebinds, passing mentions, entity levels, and manual corrections", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    noteRecordingTarget("rt-4", created.path, created.branch);
    resolve.mockRejectedValueOnce(new Error("IPC unavailable"));
    seed([user("other", 1)], bound(), { backendSessionId: "rt-4", lifecycle: "idle" });
    const h = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(h.result.current.diagnostic).toBe("IPC unavailable"); });
    expect(h.result.current.record.worktreePath).toBe(created.path);
    h.unmount();
    warn.mockRestore();

    reply({ worktree: scratch, worktrees: [main, scratch] });
    seed([user(`tie to ${scratch.branch}`, 1)]);
    const t = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(t.result.current.record.worktreePath).toBe(scratch.path); });
    reply({ selection: { kind: "entity", ...UNCACHED } });
    push(user(`tie to ${UNCACHED.id}`, 2));
    await waitFor(() => { expect(t.result.current.record).toMatchObject({ ticketId: UNCACHED.id, entityLevel: "task", worktreePath: scratch.path }); });
    reply(SELECT);
    push(user(`switch to ${TICKET.id}`, 3));
    await waitFor(() => { expect(t.result.current.record).toMatchObject({ ticketId: TICKET.id, worktreePath: null }); });
    t.unmount();

    const legacy = bound({ awaitingWorktree: ["/p"], recentWorktrees: [scratch], lastProcessedAt: at(1) });
    expect(readRecord(structuredClone(legacy))).toEqual(legacy);

    const pending = deferred<Awaited<ReturnType<typeof commands.resolveChatAssociation>>>();
    resolve.mockReturnValueOnce(pending.promise);
    seed([user(`tie ${UNCACHED.id}`, 1)]);
    const c = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(resolve).toHaveBeenCalledTimes(4); });
    await act(() => c.result.current.correct(TICKET.id.slice(0, 8)));
    await act(async () => { pending.resolve(okResult({ selection: { kind: "entity", ...UNCACHED }, worktree: scratch })); await Promise.resolve(); });
    expect(c.result.current.record.ticketId).toBe(TICKET.id);

    resolveEntity.mockResolvedValueOnce({ status: "error", error: { message: "Unknown entity" } });
    await expect(c.result.current.correct("deadbeef")).rejects.toThrow("Unknown entity");
    const oldLookup = deferred<Awaited<ReturnType<typeof commands.resolveChatAssociationEntity>>>();
    resolveEntity.mockReturnValueOnce(oldLookup.promise);
    const oldPromise = c.result.current.correct(UNCACHED.id);
    await act(() => c.result.current.correct(""));
    await act(async () => { oldLookup.resolve({ status: "ok", data: { ...UNCACHED, level: "epic" } }); await oldPromise; });
    expect(c.result.current.record.ticketId).toBeNull();
  });
});

describe("created ticket association", () => {
  const end = (successful = true): ChatMessage => ({ kind: "session_end", successful, durationMs: 1, costUsd: 0, numTurns: 1, timestamp: at(9) });
  const creation = (): ChatMessage => ({ kind: "tool_call", toolId: "create", toolName: "Bash", input: JSON.stringify({ command: 'vtb --json add "Retry" -l ticket' }), timestamp: at(2) });
  const output = (extra: Record<string, unknown> = {}): ChatMessage => ({ kind: "tool_result", toolId: "create", result: JSON.stringify({ command: "add", status: "created", task_id: TICKET.id }), isError: false, timestamp: at(3), ...extra });
  const pushTurn = (res: ChatMessage = output(), ok = true) => { push(creation()); push(res); push(end(ok)); };

  beforeEach(() => {
    vi.clearAllMocks();
    resolve.mockReset();
    vi.mocked(getProjectScopeGeneration).mockReturnValue(0);
    resolveEntity.mockResolvedValue({ status: "ok", data: TICKET });
    syntax.mockResolvedValue({ operations: [{ source: "vtb", activities: [], relationships: [], literalCommand: { name: "vtb", args: ["--json", "add", "Retry", "-l", "ticket"] } }] });
  });

  it("waits for correlated completion, persists idempotently, and retires on correction/generation/new user", async () => {
    seed([user("Create a ticket", 1)], bound({ ticketId: UNCACHED.id }));
    reply({ create_ticket: true });
    const hook = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(hook.result.current.record.awaitingTicket).toBeTruthy(); });
    push(creation());
    push(output({ result: "{" }));
    push(output());
    push(end());
    await waitFor(() => { expect(hook.result.current.record.ticketId).toBe(TICKET.id); });
    expect(readRecord(structuredClone(hook.result.current.record)).ticketId).toBe(TICKET.id);
    hook.unmount();
    renderHook(() => useDriven("s1"));
    expect(resolveEntity).toHaveBeenCalledTimes(1);

    seed([user("Create a ticket", 1)], bound());
    reply({ create_ticket: true });
    const gen = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(gen.result.current.record.awaitingTicket).toBeTruthy(); });
    vi.mocked(getProjectScopeGeneration).mockReturnValue(1);
    pushTurn();
    await waitFor(() => { expect(gen.result.current.record.awaitingTicket).toBeNull(); });
    expect(gen.result.current.diagnostic).toContain("project changed");
    gen.unmount();

    vi.mocked(getProjectScopeGeneration).mockReturnValue(0);
    seed([user("Create a ticket", 1)], bound());
    reply({ create_ticket: true });
    const inflightLookup = deferred<Awaited<ReturnType<typeof commands.resolveChatAssociationEntity>>>();
    resolveEntity.mockReturnValueOnce(inflightLookup.promise);
    const cancel = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(cancel.result.current.record.awaitingTicket).toBeTruthy(); });
    pushTurn();
    await waitFor(() => { expect(resolveEntity).toHaveBeenCalledTimes(2); });
    await act(() => cancel.result.current.correct(""));
    await act(async () => { inflightLookup.resolve({ status: "ok", data: TICKET }); await Promise.resolve(); });
    expect(cancel.result.current.record.ticketId).toBeNull();
  });

  it.each([
    ["failed command", output({ isError: true }), true, null],
    ["wrong call", output({ toolId: "other" }), true, null],
    ["child result", output({ parentToolUseId: "child" }), true, null],
    ["cancelled turn", output(), false, null],
    ["task lookup", output(), true, { status: "ok" as const, data: { ...TICKET, level: "task" as const } }],
    ["foreign lookup", output(), true, { status: "error" as const, error: { message: "No eligible entity" } }],
  ])("keeps prior association for %s", async (_, res, successful, lookupRes) => {
    seed([user("Create a ticket", 1)], bound({ ticketId: UNCACHED.id }));
    reply({ create_ticket: true });
    if (lookupRes) resolveEntity.mockResolvedValueOnce(lookupRes);
    const hook = renderHook(() => useDriven("s1"));
    await waitFor(() => { expect(hook.result.current.record.awaitingTicket).toBeTruthy(); });
    pushTurn(res, successful);
    await waitFor(() => { expect(hook.result.current.record.awaitingTicket).toBeNull(); });
    expect(hook.result.current.record.ticketId).toBe(UNCACHED.id);
    expect(hook.result.current.diagnostic).toBeTruthy();
  });
});
