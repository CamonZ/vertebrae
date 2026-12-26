import { act, render, screen, waitFor } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { commands } from "../bindings";
import { phaseOf } from "../chat/chatSession";
import { createLocalSession } from "../chat/openChat";
import { ChatHeader } from "../components/ChatWindow/ChatHeader";
import { lookupChat, useChatStore, type ChatSession } from "../stores/chatStore";
import { emptyChatAssociation } from "../utils/chatAssociation/defaultWorktree";
import { readRecord } from "../utils/chatAssociation/state";
import { normalizeLocalChatSession, toIndexEntry } from "../utils/localChatIndex";
import { localChatWorktreeSlug } from "../utils/localChatSessionGroups";
import { resolveSessionCheckout, useCheckoutRecovery } from "./localChatCheckout";
import { knownWorkingDir, sessionLaunchInput } from "./localChatLaunch";
import { doStartSession, sendOrRecoverTurn } from "./localChatTurnDelivery";

vi.mock("./useDaemonConnectionState", () => ({
  canSendChatCommandsNow: () => true,
}));

const GIT_ROOT = "/workspace/vertebrae";
const GONE_WT = "/workspace/vertebrae-4e69839d";
const MULTI_REPO_ROOT = "/workspace/tradebananas";
const NESTED_WT = "/workspace/tradebananas/market_processor-f6f6bf5e";

afterEach(() => {
  vi.restoreAllMocks();
  useChatStore.setState({ sessions: {} });
});

function buildLivePhase(base: ChatSession, backend?: string | null, streaming?: boolean): ChatSession["phase"] {
  if (!backend) return base.phase;
  if (streaming) {
    return { ...phaseOf(base), kind: "streaming", backend, turn: { phase: "active", turnId: "turn-1", localId: "local-1" } };
  }
  return { ...phaseOf(base), kind: "idle", backend, turn: null };
}

function seedSelectedWorktreeSession({
  projectPath = GIT_ROOT,
  worktreePath = GONE_WT,
  branch = "fix/4e69839d",
  selectedWorktree = true,
  backend = null,
  streaming = false,
}: {
  projectPath?: string;
  worktreePath?: string;
  branch?: string | null;
  selectedWorktree?: boolean;
  backend?: string | null;
  streaming?: boolean;
} = {}) {
  const base = createLocalSession("Worktree chat", projectPath);
  const livePhase = buildLivePhase(base, backend, streaming);
  const session: ChatSession = {
    ...base,
    providerResumeId: "resume-123",
    providerId: "anthropic-profile",
    messages: [
      { kind: "user", text: "Inspect the bug", timestamp: "2026-12-26T00:00:00.000Z" },
      { kind: "assistant", text: "Found it.", timestamp: "2026-12-26T00:00:01.000Z" },
    ],
    messageCount: 2,
    hasUserMessage: true,
    association: {
      ...emptyChatAssociation,
      ticketId: "4e69839d-624c-4b83-aa7e-4ed7122e3cf0",
      ticketTitle: "Remove worktree picker",
      entityLevel: "ticket",
      worktreePath,
      branch,
      prBranch: branch,
      selectedWorktree,
      repositoryRoot: projectPath,
      recentWorktrees: [{ path: worktreePath, branch }],
    },
    ...(backend ? { backendSessionId: backend } : {}),
    ...(livePhase ? { phase: livePhase } : {}),
  };
  useChatStore.setState({ sessions: { [session.id]: session } });
  return session;
}

function headerContext(session: ChatSession | null) {
  const projectPath = session?.projectPath ?? null;
  const worktreePath = readRecord(session?.association).worktreePath;
  const slug = localChatWorktreeSlug(worktreePath, projectPath);
  return {
    label: session?.label ?? "Chat",
    projectLabel: projectPath?.split("/").pop() ?? "Project",
    worktree: worktreePath && slug ? { slug, path: worktreePath } : null,
  };
}

function RecoveryHarness({ sessionId, onCloseIdle }: { sessionId: string; onCloseIdle: () => void }) {
  const session = useChatStore((s) => s.sessions[sessionId] as ChatSession | undefined) ?? null;
  const error = useCheckoutRecovery(sessionId, session, onCloseIdle);
  const { label, projectLabel, worktree } = headerContext(session);
  return (
    <div>
      <ChatHeader label={label} attention={{ state: "idle", reason: null, since: null }} isClosing={false} canStopGeneration={false} onClearMessages={() => undefined} onStopGeneration={() => undefined} projectLabel={projectLabel} worktree={worktree} />
      {error && <div role="alert" data-testid="local-chat-checkout-error">{error}</div>}
    </div>
  );
}

test("recovers a deleted worktree on reopen to a Git project root without a picker and persists across restart", async () => {
  const session = seedSelectedWorktreeSession();
  vi.spyOn(commands, "resolveChatCheckout").mockResolvedValue({
    kind: "recovered_to_project_root",
    project_root: GIT_ROOT,
    worktree: { path: GIT_ROOT, branch: "master" },
  });
  const closeIdle = vi.fn();

  render(<RecoveryHarness sessionId={session.id} onCloseIdle={closeIdle} />);

  await waitFor(() => {
    expect(screen.queryByTestId("local-chat-worktree-context")).toBeNull();
  });
  expect(screen.getByTestId("local-chat-project-context")).toHaveTextContent("vertebrae");
  expect(document.querySelector("dialog")).toBeNull();
  expect(screen.queryByRole("button", { name: /Choose worktree|Checkout unavailable/ })).toBeNull();
  expect(closeIdle).not.toHaveBeenCalled();

  const saved = lookupChat(session.id);
  if (!saved) throw new Error("Missing saved session");
  expect(saved.messages).toHaveLength(2);
  expect(saved.providerResumeId).toBe("resume-123");

  const reopened = normalizeLocalChatSession(toIndexEntry(saved));
  if (!reopened) throw new Error("Missing reopened session");
  expect(reopened.association).toMatchObject({
    ticketId: "4e69839d-624c-4b83-aa7e-4ed7122e3cf0",
    ticketTitle: "Remove worktree picker",
    worktreePath: GIT_ROOT,
    branch: "master",
    defaultWorktree: true,
    recentWorktrees: [],
  });
  expect((reopened.association as Record<string, unknown>).selectedWorktree).toBeUndefined();
  expect((reopened.association as Record<string, unknown>).prBranch).toBeUndefined();

  expect(sessionLaunchInput(reopened, "backend-2", knownWorkingDir(reopened))).toMatchObject({
    working_dir: GIT_ROOT,
    recording_worktree: GIT_ROOT,
    recording_branch: "master",
    provider_resume_id: "resume-123",
  });
});

test("recovers a deleted worktree while open before the next turn by closing the stale backend and launching in project root", async () => {
  const session = seedSelectedWorktreeSession({ backend: "stale-backend" });
  vi.spyOn(commands, "resolveChatCheckout")
    .mockResolvedValueOnce({
      kind: "recovered_to_project_root",
      project_root: GIT_ROOT,
      worktree: { path: GIT_ROOT, branch: "master" },
    })
    .mockResolvedValue({ kind: "valid" });
  const closeSpy = vi
    .spyOn(commands, "closeLocalChatSession")
    .mockResolvedValue({ status: "ok", data: null });
  const createSpy = vi
    .spyOn(commands, "createLocalChatSession")
    .mockResolvedValue({ status: "ok", data: null });
  const sendSpy = vi.spyOn(commands, "sendLocalChatMessage");

  const delivered = await sendOrRecoverTurn("stale-backend", session.id, "Continue in root");

  expect(delivered).toBe(true);
  expect(closeSpy).toHaveBeenCalledWith("stale-backend");
  expect(sendSpy).not.toHaveBeenCalled();
  expect(createSpy).toHaveBeenCalledWith(
    expect.objectContaining({
      working_dir: GIT_ROOT,
      recording_worktree: GIT_ROOT,
      recording_branch: "master",
      provider_resume_id: "resume-123",
      initial_prompt: "Continue in root",
    })
  );
});

test("non-Git multi-repo folder keeps nested worktree through discovery errors and recovers to root on confirmed removal", async () => {
  const session = seedSelectedWorktreeSession({
    projectPath: MULTI_REPO_ROOT,
    worktreePath: NESTED_WT,
    branch: "fix/f6f6bf5e",
    selectedWorktree: true,
  });

  // Inconclusive (e.g. permission denied) leaves the nested worktree intact.
  const resolveSpy = vi
    .spyOn(commands, "resolveChatCheckout")
    .mockResolvedValueOnce({ kind: "inconclusive", reason: "permission denied" });
  const first = await resolveSessionCheckout(session.id);
  expect(first).toMatchObject({ kind: "ok", recovered: false });
  expect(knownWorkingDir(lookupChat(session.id) ?? session)).toBe(NESTED_WT);

  // IPC / discovery error also leaves the nested worktree intact.
  resolveSpy.mockRejectedValueOnce(new Error("inventory timeout"));
  const second = await resolveSessionCheckout(session.id);
  expect(second).toMatchObject({ kind: "ok", recovered: false });
  expect(knownWorkingDir(lookupChat(session.id) ?? session)).toBe(NESTED_WT);

  // Confirmed removal falls back to the non-Git multi-repo root with no stale branch/recording target.
  resolveSpy.mockResolvedValueOnce({
    kind: "recovered_to_project_root",
    project_root: MULTI_REPO_ROOT,
    worktree: null,
  });
  const createSpy = vi
    .spyOn(commands, "createLocalChatSession")
    .mockResolvedValue({ status: "ok", data: null });

  expect(await doStartSession(lookupChat(session.id) ?? session, session.id, "Resume at root")).toBe(
    true
  );
  expect(createSpy).toHaveBeenCalledWith(
    expect.objectContaining({
      working_dir: MULTI_REPO_ROOT,
      recording_worktree: null,
      recording_branch: null,
      provider_resume_id: "resume-123",
      initial_prompt: "Resume at root",
    })
  );
  expect(lookupChat(session.id)?.association).toMatchObject({
    ticketId: "4e69839d-624c-4b83-aa7e-4ed7122e3cf0",
    worktreePath: null,
    branch: null,
  });
});

test("leaves valid worktrees and in-flight turns alone", async () => {
  const validSession = seedSelectedWorktreeSession({
    projectPath: MULTI_REPO_ROOT,
    worktreePath: NESTED_WT,
    branch: "fix/f6f6bf5e",
  });
  vi.spyOn(commands, "resolveChatCheckout").mockResolvedValue({ kind: "valid" });
  const validResult = await resolveSessionCheckout(validSession.id);
  expect(validResult).toMatchObject({ kind: "ok", recovered: false });
  expect(lookupChat(validSession.id)).toBe(validSession);

  const streamingSession = seedSelectedWorktreeSession({
    backend: "live-backend",
    streaming: true,
  });
  vi.spyOn(commands, "resolveChatCheckout").mockResolvedValue({
    kind: "recovered_to_project_root",
    project_root: GIT_ROOT,
    worktree: { path: GIT_ROOT, branch: "master" },
  });
  const inFlightResult = await resolveSessionCheckout(streamingSession.id);
  expect(inFlightResult).toMatchObject({ kind: "ok", recovered: false });
  expect(lookupChat(streamingSession.id)).toBe(streamingSession);
});

test("shows an actionable error without choosing an unrelated directory when the project directory is also unavailable", async () => {
  const session = seedSelectedWorktreeSession();
  const reason =
    "The associated worktree was removed and the configured project directory '/workspace/vertebrae' does not exist. Restore the project directory or update the project path in Settings.";
  vi.spyOn(commands, "resolveChatCheckout").mockResolvedValue({
    kind: "project_unavailable",
    project_root: GIT_ROOT,
    reason,
  });
  const createSpy = vi.spyOn(commands, "createLocalChatSession");

  render(<RecoveryHarness sessionId={session.id} onCloseIdle={vi.fn()} />);
  expect(await screen.findByTestId("local-chat-checkout-error")).toHaveTextContent(reason);
  expect(document.querySelector("dialog")).toBeNull();

  let started = true;
  await act(async () => {
    started = await doStartSession(session, session.id, "Try sending");
  });
  expect(started).toBe(false);
  expect(createSpy).not.toHaveBeenCalled();
  expect(lookupChat(session.id)?.messages.at(-1)).toMatchObject({
    kind: "error",
    message: reason,
  });
});

test("guards concurrent idle sends while async checkout recovery is in flight", async () => {
  const session = seedSelectedWorktreeSession({ backend: "stale-backend" });
  let finishProbe!: (status: { kind: "valid" }) => void;
  vi.spyOn(commands, "resolveChatCheckout").mockReturnValueOnce(new Promise((resolve) => { finishProbe = resolve; }));
  const sendSpy = vi.spyOn(commands, "sendLocalChatMessage").mockResolvedValue({ status: "ok", data: true });
  const first = sendOrRecoverTurn("stale-backend", session.id, "first");
  const duplicate = sendOrRecoverTurn("stale-backend", session.id, "second");
  finishProbe({ kind: "valid" });
  expect(await Promise.all([first, duplicate])).toEqual([true, false]);
  expect(sendSpy).toHaveBeenCalledTimes(1);
});
