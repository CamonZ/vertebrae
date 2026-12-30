import { readRecord } from "../utils/chatAssociation/state";
import { optionalPhase } from "../chat/chatSession";
import { commands, type LocalChatSessionError, type Result } from "../bindings";
import { canSendChatCommandsNow } from "./useDaemonConnectionState";
import { useChatStore, lookupChat, type ChatSession, type LocalChatLifecycle } from "../stores/chatStore";
import { phaseOf, type PhaseEvent } from "../chat/sessionPhase";
import { getConnectionGeneration, getProjectScopeGeneration } from "../stores/projectSelection";
import { localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import { pendingAcpHistory } from "../utils/acpTranscriptPersistence";
import { flushPendingLocalChatText } from "../utils/localChatTextBatch";
import { commandErrorMessage, isSessionNotFoundError } from "../utils/localChatCommandError";
import {
  currentProjectPath, knownWorkingDir, newBackendSessionId,
  sessionLaunchInput, sessionPermissionMode, takeStandbyId,
} from "./localChatLaunch";
import { needsCheckoutProbe, resolveSessionCheckout } from "./localChatCheckout";
import { associationRecordingTarget, forgetRecordingTarget, noteRecordingTarget } from "./useChatAssociation";
import { inferSessionTitleInBackground } from "./localChatTitles";

const now = () => new Date().toISOString();
const store = useChatStore.getState;
const send = (id: string, event: PhaseEvent) => store().dispatch(id, event);
export const currentBackendSessionId = (id: string) => optionalPhase(lookupChat(id))?.backend ?? null;
export const currentActiveTurnLocalId = (id: string) => optionalPhase(lookupChat(id))?.turn?.localId ?? null;

type Delivery = () => Promise<Result<boolean | null, LocalChatSessionError>>;
type Options = { addUserMessage?: boolean; deliver?: Delivery };
type Attempt = { backend: string; localId: string };

function begin(id: string, backend: string, mode: "sending" | "starting" | "resuming", text: string | null, echo: boolean) {
  const attempt = { backend, localId: crypto.randomUUID() };
  return send(id, { domain: "session", kind: "sendStarted", ...attempt, mode, text, echo, timestamp: now() }) ? attempt : null;
}

function failed(id: string, attempt: Attempt, error: unknown, launch: boolean) {
  const changed = send(id, {
    domain: "session", kind: "sendFailed", ...attempt, error: commandErrorMessage(error),
    launch, detach: launch || isSessionNotFoundError(error), timestamp: now(),
  });
  if (changed && launch) forgetRecordingTarget(attempt.backend);
  return false;
}

const recoveringTurns = new Set<string>();
/** Whether a submitted message waits for its checkout or history, before its turn starts. */
export const isPreparingTurn = (id: string) => recoveringTurns.has(id);

function missingHistory(s: ChatSession) {
  return s.harness === "acp" && !readRecord(s.association).freshProvider && !s.providerResumeId && (s.messages.some((m) => m.kind === "assistant") || (s.messageCount ?? 0) > s.messages.length);
}

export async function doStartSession(session: ChatSession, id: string, prompt?: string, options: Options = {}) {
  if (!canSendChatCommandsNow()) return false;
  const recovery = session.harness === "acp" && pendingAcpHistory(id);
  if (recovery) {
    const generation = getConnectionGeneration();
    recoveringTurns.add(id);
    try {
      await recovery;
    } finally {
      recoveringTurns.delete(id);
    }
    const latest = lookupChat(id);
    if (!latest || phaseOf(latest).backend || generation !== getConnectionGeneration()) return false;
    session = latest;
  }
  if (missingHistory(session)) {
    store().addMessage(id, { kind: "error", message: "This ACP conversation has no saved adapter session. Start a new chat to continue.", timestamp: now() });
    return false;
  }
  return launch(session, id, prompt || null, options.addUserMessage !== false);
}

function createBackendSession(s: ChatSession, backend: string, dir: string | null, text: string | null) {
  const input = sessionLaunchInput(s, backend, dir);
  noteRecordingTarget(backend, input.recording_worktree ?? null, input.recording_branch ?? null);
  return commands.createLocalChatSession({ ...input, initial_prompt: text });
}

function launchAttempt(s: ChatSession, id: string, text: string | null, echo: boolean) {
  return begin(id, takeStandbyId(id) ?? newBackendSessionId(id), s.providerResumeId ? "resuming" : "starting", text, echo);
}

const isPendingAttempt = (id: string, attempt: Attempt) => lookupChat(id)?.phase?.command === attempt.localId;

// Wait for the backend to exist before sending a follow-up during launch.
const launches = new Map<string, Promise<boolean>>();

async function launch(s: ChatSession, id: string, text: string | null, echo: boolean) {
  const attempt = launchAttempt(s, id, text, echo);
  if (!attempt) return false;
  const pending = finishLaunch(s, id, text, echo, attempt);
  launches.set(attempt.backend, pending);
  try {
    return await pending;
  } finally {
    launches.delete(attempt.backend);
  }
}

function launchTargetFrom(
  fallback: ChatSession,
  dir: string | null,
  checkout: Awaited<ReturnType<typeof resolveSessionCheckout>>
) {
  if (checkout?.kind === "unavailable") return { kind: "unavailable" as const, reason: checkout.reason };
  const session = checkout?.kind === "ok" ? checkout.session : fallback;
  const effectiveDir = checkout?.kind === "ok" && checkout.recovered ? (knownWorkingDir(session) ?? dir) : dir;
  return { kind: "ok" as const, session, dir: effectiveDir };
}

async function resolveLaunchTarget(s: ChatSession, id: string, attempt: Attempt) {
  const dir = knownWorkingDir(s) ?? (await currentProjectPath());
  if (!isPendingAttempt(id, attempt)) return null;
  const checkout = await resolveSessionCheckout(id, dir, { allowPendingLaunch: attempt.localId });
  return isPendingAttempt(id, attempt) ? launchTargetFrom(s, dir, checkout) : null;
}

async function finishLaunch(s: ChatSession, id: string, text: string | null, echo: boolean, attempt: Attempt) {
  const generation = getProjectScopeGeneration();
  try {
    const target = await resolveLaunchTarget(s, id, attempt);
    if (!target) return false;
    if (target.kind === "unavailable") return failed(id, attempt, new Error(target.reason), true);
    const result = await createBackendSession(target.session, attempt.backend, target.dir, text);
    if (result.status === "error") return failed(id, attempt, result.error, true);
    if (send(id, { domain: "session", kind: "sendAccepted", ...attempt, streaming: !!text && !result.data?.paused }) && generation === getProjectScopeGeneration()) {
      inferSessionTitleInBackground(target.session, echo ? text : null, target.dir);
    }
    return true;
  } catch (error) {
    return failed(id, attempt, error, true);
  }
}

export function localChatTurnSettings(s: ChatSession) {
  return {
    speed_tier: s.selectedSpeedTier ?? null,
    model_id: s.selectedModelId ?? null,
    reasoning_effort: s.selectedReasoningEffort ?? null,
    permission_mode: sessionPermissionMode(s),
  };
}

// The daemon commits the follow-up before acknowledging it. Echo only the
// accepted message, without creating a second, replayable desktop queue.
export async function queueFollowup(session: ChatSession, backend: string, content: string) {
  const { id } = session;
  const pending = launches.get(backend);
  if (pending && !(await pending)) return;
  if (currentBackendSessionId(id) !== backend) return;
  try {
    if (!canSendChatCommandsNow()) throw new Error("Cannot queue a message while disconnected");
    const result = await commands.sendLocalChatMessage(backend, content, localChatTurnSettings(session));
    if (result.status === "error") throw new Error(commandErrorMessage(result.error));
    if (currentBackendSessionId(id) === backend) store().addMessage(id, { kind: "user", text: content, timestamp: now() });
  } catch (error) {
    if (currentBackendSessionId(id) === backend) store().addMessage(id, { kind: "error", message: commandErrorMessage(error), timestamp: now() });
  }
}

export async function doSendMessage(backend: string, id: string, content: string, options: Options = {}) {
  const session = lookupChat(id);
  if (!session) return false;
  if (!canSendChatCommandsNow()) return false;
  const attempt = begin(id, backend, "sending", content, options.addUserMessage !== false);
  if (!attempt) return false;
  try {
    const result = await (options.deliver?.() ?? commands.sendLocalChatMessage(backend, content, localChatTurnSettings(session)));
    if (result.status === "error") return failed(id, attempt, result.error, false);
    const streaming = result.data !== false;
    send(id, { domain: "session", kind: "sendAccepted", ...attempt, streaming });
    // A daemon-queued message has transferred ownership even while idle.
    return !options.deliver || streaming;
  } catch (error) {
    return failed(id, attempt, error, false);
  }
}

async function applyRecoveredTurn(
  backend: string,
  id: string,
  session: ChatSession,
  workingDirChanged: boolean,
  content: string,
  options: Options
): Promise<boolean> {
  if (workingDirChanged) {
    const closed = await doCloseSession(backend, id, { markClosed: false });
    return closed ? doStartSession(session, id, content, options) : false;
  }
  const { worktreePath, branch } = associationRecordingTarget(session.association);
  noteRecordingTarget(backend, worktreePath, branch);
  await commands.setLocalChatRecordingWorktree(backend, worktreePath, branch).catch(() => undefined);
  return doSendMessage(backend, id, content, options);
}

async function recoverAndSendTurn(backend: string, id: string, content: string, options: Options): Promise<boolean> {
  if (recoveringTurns.has(id)) return false;
  recoveringTurns.add(id);
  try {
    const checkout = await resolveSessionCheckout(id);
    if (currentBackendSessionId(id) !== backend) return false;
    if (checkout?.kind === "unavailable") {
      store().addMessage(id, { kind: "error", message: checkout.reason, timestamp: now() });
      return false;
    }
    if (checkout?.kind === "ok" && checkout.recovered) {
      return await applyRecoveredTurn(backend, id, checkout.session, checkout.workingDirChanged, content, options);
    }
    return await doSendMessage(backend, id, content, options);
  } finally {
    recoveringTurns.delete(id);
  }
}

export function sendOrRecoverTurn(backend: string, id: string, content: string, options: Options = {}): Promise<boolean> {
  const session = lookupChat(id);
  if (!session || !needsCheckoutProbe(session)) return doSendMessage(backend, id, content, options);
  return recoverAndSendTurn(backend, id, content, options);
}

export function deliverLocalChatTurn(id: string, content: string): Promise<boolean> {
  const s = lookupChat(id);
  if (!s) return Promise.resolve(false);
  const { backend } = phaseOf(s);
  return backend ? sendOrRecoverTurn(backend, id, content, { addUserMessage: false }) : doStartSession(s, id, content, { addUserMessage: false });
}

function ready(s: ChatSession, resume: boolean) {
  const p = phaseOf(s);
  return (p.kind === "idle" || (resume && p.kind === "error")) && (!s.queuePaused || resume) && !p.delivery && !p.steering;
}

export async function flushNextQueuedMessage(id: string, resume = false): Promise<boolean> {
  const s = lookupChat(id);
  const content = s?.queuedMessages?.[0];
  if (!s || !content || !ready(s, resume)) return false;
  if (!localChatCapabilities(s.harness).recoverQueue) {
    store().dispatch(id, { domain: "runtime", kind: "shift" });
    return deliverLocalChatTurn(id, content);
  }
  const request = {};
  send(id, { domain: "session", kind: "queueDelivery", request });
  let delivered = false;
  try {
    delivered = await deliverLocalChatTurn(id, content);
    return delivered;
  } finally {
    send(id, { domain: "session", kind: "queueSettled", request, revision: s.queueRevision, content, delivered });
  }
}

export async function steerLocalChatTurn(id: string, backend: string, turnId: string, content: string) {
  const generation = getConnectionGeneration();
  const request = {};
  if (!send(id, { domain: "session", kind: "steeringStarted", backend, turnId, request })) {
    throw new Error("The turn changed or another steering message is pending");
  }
  let delivered: string | null = null;
  try {
    const result = await commands.steerLocalChatTurn(backend, turnId, content);
    if (result.status === "error") throw new Error("SendFailed" in result.error ? result.error.SendFailed : "The chat session has ended");
    delivered = result.data;
    return delivered;
  } finally {
    const current = generation === getConnectionGeneration();
    const released = send(id, { domain: "session", kind: "steeringSettled", request, turnId: current ? delivered : null });
    // Only legacy, unsent drafts can be waiting on this reservation.
    if (current && released && lookupChat(id)?.queuedMessages?.length) void flushNextQueuedMessage(id);
  }
}

type CloseOptions = {
  expectedActiveTurnLocalId?: string;
  failureLifecycle?: LocalChatLifecycle;
  preserveInterrupted?: boolean;
  interruptTurnId?: string | null | undefined;
  markClosed?: boolean;
};

export async function doCloseSession(backend: string, id: string | null, options: CloseOptions = {}) {
  flushPendingLocalChatText();
  const owns = (key: string | null): key is string => !!key && currentBackendSessionId(key) === backend;
  if (owns(id)) send(id, { domain: "session", kind: "closing" });
  try {
    const result = await commands.closeLocalChatSession(backend);
    if (result.status === "error" && !isSessionNotFoundError(result.error)) throw new Error(commandErrorMessage(result.error));
    if (owns(id)) {
      if (options.markClosed) store().markSessionClosed(id);
      else send(id, { domain: "session", kind: "sessionClosed", closed: false, interrupt: !!options.preserveInterrupted, timestamp: now() });
    }
    return true;
  } catch (error) {
    if (owns(id)) restoreClose(id, error, options);
    return false;
  }
}

function restoreClose(id: string, error: unknown, options: CloseOptions) {
  const expected = options.expectedActiveTurnLocalId;
  if (!expected) {
    store().dispatch(id, { domain: "activity", kind: "phase", phase: { lifecycle: "error", lifecycleError: commandErrorMessage(error) } });
    return;
  }
  const turn = currentActiveTurnLocalId(id);
  if (!turn) store().dispatch(id, { domain: "activity", kind: "phase", phase: { lifecycle: "idle", lifecycleError: null } });
  else if (turn === expected) {
    store().restoreActiveTurn(id, expected);
    const lifecycle = options.failureLifecycle ?? "streaming";
    store().dispatch(id, {
      domain: "activity", kind: "phase",
      phase: lifecycle === "error" ? { lifecycle: "error", lifecycleError: commandErrorMessage(error) } : { lifecycle, lifecycleError: null },
    });
  }
}
