import { readRecord } from "../utils/chatAssociation/state";
import { commands, type LocalChatSessionError, type Result } from "../bindings";
import { canSendChatCommandsNow } from "./useDaemonConnectionState";
import { useChatStore, lookupChat, type ChatSession } from "../stores/chatStore";
import { phaseOf, type PhaseEvent } from "../chat/sessionPhase";
import { submissionsOf, type SubmissionStep } from "../chat/submissions";
import { getConnectionGeneration, getProjectScopeGeneration } from "../stores/projectSelection";
import { localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import { pendingAcpHistory } from "../utils/acpTranscriptPersistence";
import { commandErrorMessage, isSessionNotFoundError } from "../utils/localChatCommandError";
import {
  currentProjectPath, knownWorkingDir, newBackendSessionId,
  sessionLaunchInput, sessionPermissionMode, takeStandbyId,
} from "./localChatLaunch";
import { closeBackendSession, currentBackendSessionId, doCloseSession } from "./localChatClose";
import { BUSY, CLOSED, isAccepted, OFFLINE, refusal, rejected, WITHDRAWN, type Outcome } from "./localChatOutcome";
import { needsCheckoutProbe, resolveSessionCheckout, type CheckoutResolution } from "./localChatCheckout";
import { associationRecordingTarget, forgetRecordingTarget, noteRecordingTarget } from "./useChatAssociation";
import { inferSessionTitleInBackground } from "./localChatTitles";
import { updateQueue } from "./localChatQueue";

const now = () => new Date().toISOString();
const store = useChatStore.getState;
const send = (id: string, event: PhaseEvent) => store().dispatch(id, event);

type Delivery = () => Promise<Result<boolean | null, LocalChatSessionError>>;
/** `submission` is the composer message being delivered. Without one, nobody waits for the outcome but the caller. */
type Options = { addUserMessage?: boolean; deliver?: Delivery; submission?: string };
type Attempt = { backend: string; localId: string };

/** Whether `submission` is still this delivery's to send. */
export function owns(id: string, submission: string | undefined) {
  return submission === undefined || submissionsOf(lookupChat(id)).some((s) => s.id === submission && s.kind === "active");
}

export function reach(id: string, submission: string | undefined, step: SubmissionStep) {
  if (submission !== undefined) store().dispatch(id, { domain: "submission", kind: "step", id: submission, step });
}

function begin(id: string, backend: string, mode: "sending" | "starting" | "resuming", text: string | null, options: Options) {
  const { submission } = options;
  const attempt = { backend, localId: crypto.randomUUID() };
  const timestamp = submissionsOf(lookupChat(id)).find((s) => s.id === submission)?.timestamp ?? now();
  const echo = options.addUserMessage !== false;
  return send(id, { domain: "session", kind: "sendStarted", ...attempt, mode, text, echo, timestamp, submission }) ? attempt : null;
}

function failed(id: string, attempt: Attempt, error: unknown, launch: boolean, uncertain?: boolean): Outcome {
  const changed = send(id, {
    domain: "session", kind: "sendFailed", ...attempt, error: commandErrorMessage(error),
    launch, detach: launch || isSessionNotFoundError(error), timestamp: now(),
  });
  if (changed && launch) forgetRecordingTarget(attempt.backend);
  const outcome = refusal(error);
  return outcome.kind === "rejected" && uncertain !== undefined ? { ...outcome, uncertain } : outcome;
}

/** The daemon queued a message that was to start a turn, so its row came too early. */
function moveRowToQueue(id: string, backend: string, text: string | null) {
  const row = lookupChat(id)?.messages.filter((m) => m.kind === "user" && m.text === text).at(-1);
  if (!row || !text) return;
  store().dispatch(id, { domain: "staging", kind: "echoed", text, timestamp: row.timestamp });
  // The daemon names it when asked, and the open chat keeps asking.
  void updateQueue(id, backend, "Inspect").catch(() => undefined);
}

const recoveringTurns = new Set<string>();
/** Whether a submitted message waits for its checkout or history, before its turn starts. */
export const isPreparingTurn = (id: string) => recoveringTurns.has(id);

/** An ACP agent that cannot resume keeps the only copy of its context. */
export function missingHistory(s: ChatSession) {
  return s.harness === "acp" && !readRecord(s.association).freshProvider && !s.providerResumeId && (s.messages.some((m) => m.kind === "assistant") || (s.messageCount ?? 0) > s.messages.length);
}

export async function doStartSession(session: ChatSession, id: string, prompt?: string, options: Options = {}) {
  return isAccepted(await startTurn(session, id, prompt, options));
}

export async function startTurn(session: ChatSession, id: string, prompt?: string, options: Options = {}): Promise<Outcome> {
  if (!canSendChatCommandsNow()) return rejected(OFFLINE);
  const recovery = session.harness === "acp" && pendingAcpHistory(id);
  if (recovery) {
    const interrupted = await historySaved(recovery, id, options.submission);
    if (interrupted) return interrupted;
    session = lookupChat(id) ?? session;
  }
  if (missingHistory(session)) {
    return refuse(id, "This ACP conversation has no saved adapter session. Start a new chat to continue.", options);
  }
  return launch(session, id, prompt || null, options);
}

async function historySaved(recovery: Promise<unknown>, id: string, submission: string | undefined): Promise<Outcome | null> {
  reach(id, submission, "history");
  const generation = getConnectionGeneration();
  recoveringTurns.add(id);
  try {
    await recovery;
  } finally {
    recoveringTurns.delete(id);
  }
  const latest = lookupChat(id);
  if (!latest || !owns(id, submission)) return WITHDRAWN;
  return phaseOf(latest).backend || generation !== getConnectionGeneration() ? BUSY : null;
}

/** A composer message keeps its own reason; anything else says it in the transcript. */
function refuse(id: string, reason: string, { submission }: Options): Outcome {
  if (submission === undefined) store().addMessage(id, { kind: "error", message: reason, timestamp: now() });
  return rejected(reason);
}

function createBackendSession(s: ChatSession, backend: string, dir: string | null, text: string | null) {
  const input = sessionLaunchInput(s, backend, dir);
  noteRecordingTarget(backend, input.recording_worktree ?? null, input.recording_branch ?? null);
  return commands.createLocalChatSession({ ...input, initial_prompt: text });
}

function launchAttempt(s: ChatSession, id: string, text: string | null, options: Options) {
  return begin(id, takeStandbyId(id) ?? newBackendSessionId(id), s.providerResumeId ? "resuming" : "starting", text, options);
}

const isPendingAttempt = (id: string, attempt: Attempt) => lookupChat(id)?.phase?.command === attempt.localId;

// Wait for the backend to exist before sending a follow-up during launch.
const launches = new Map<string, Promise<Outcome>>();

async function launch(s: ChatSession, id: string, text: string | null, options: Options): Promise<Outcome> {
  const attempt = launchAttempt(s, id, text, options);
  if (!attempt) return BUSY;
  const pending = finishLaunch(s, id, text, options, attempt);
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
  // Another check may have moved the chat to a new checkout during this one.
  return { kind: "ok" as const, session, dir: knownWorkingDir(session) ?? dir };
}

async function resolveLaunchTarget(s: ChatSession, id: string, attempt: Attempt) {
  const dir = knownWorkingDir(s) ?? (await currentProjectPath());
  if (!isPendingAttempt(id, attempt)) return null;
  const checkout = await resolveSessionCheckout(id, dir, { allowPendingLaunch: attempt.localId });
  return isPendingAttempt(id, attempt) ? launchTargetFrom(s, dir, checkout) : null;
}

async function finishLaunch(s: ChatSession, id: string, text: string | null, options: Options, attempt: Attempt): Promise<Outcome> {
  const { submission } = options;
  let target: Awaited<ReturnType<typeof resolveLaunchTarget>>;
  try {
    reach(id, submission, "checkout");
    target = await resolveLaunchTarget(s, id, attempt);
  } catch (error) {
    return failed(id, attempt, error, true, false);
  }
  if (!target) return rejected(CLOSED);
  if (!owns(id, submission)) return failed(id, attempt, CLOSED, true);
  if (target.kind === "unavailable") return failed(id, attempt, target.reason, true);
  reach(id, submission, s.providerResumeId ? "resuming" : "starting");
  return createLaunch(target, id, text, options, attempt);
}

/** A close can reach the daemon before the session it is for, so one that started afterwards is closed here. */
function endIfLeft(id: string, backend: string) {
  const phase = lookupChat(id)?.phase;
  if (phase?.backend === backend && phase.kind !== "closing") return;
  void closeBackendSession(backend);
}

type LaunchTarget = Extract<ReturnType<typeof launchTargetFrom>, { kind: "ok" }>;

async function createLaunch({ session, dir }: LaunchTarget, id: string, text: string | null, options: Options, attempt: Attempt): Promise<Outcome> {
  const generation = getProjectScopeGeneration();
  try {
    const result = await createBackendSession(session, attempt.backend, dir, text);
    if (result.status === "error") return failed(id, attempt, result.error, true);
    endIfLeft(id, attempt.backend);
    const streaming = !result.data?.paused;
    if (send(id, { domain: "session", kind: "sendAccepted", ...attempt, streaming: !!text && streaming }) && generation === getProjectScopeGeneration()) {
      inferSessionTitleInBackground(session, options.addUserMessage !== false ? text : null, dir);
    }
    if (!streaming) moveRowToQueue(id, attempt.backend, text);
    return { kind: "accepted", streaming };
  } catch (error) {
    return failed(id, attempt, error, true, true);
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

// The daemon commits the follow-up before acknowledging it. It is staged until
// the daemon reports that its turn started.
export async function queueFollowup(session: ChatSession, backend: string, content: string, submission: string): Promise<Outcome> {
  const { id } = session;
  const pending = launches.get(backend);
  if (pending) {
    reach(id, submission, "conversation");
    await pending;
    if (!owns(id, submission)) return WITHDRAWN;
    if (currentBackendSessionId(id) !== backend) return BUSY;
  }
  if (!canSendChatCommandsNow()) return rejected(OFFLINE);
  reach(id, submission, "queueing");
  try {
    const result = await commands.submitLocalChatMessage(backend, submission, content, localChatTurnSettings(session));
    if (result.status === "error") return refusal(result.error);
    if (currentBackendSessionId(id) !== backend) return rejected("The conversation ended while this message was being queued.", true);
    store().dispatch(id, { domain: "staging", kind: "accepted", id: submission, state: result.data.state.kind, timestamp: now() });
    return { kind: "accepted", streaming: true };
  } catch (error) {
    return refusal(error);
  }
}

export async function doSendMessage(backend: string, id: string, content: string, options: Options = {}) {
  const outcome = await sendTurn(backend, id, content, options);
  // A daemon-queued message has transferred ownership even while idle.
  return outcome.kind === "accepted" && (!options.deliver || outcome.streaming);
}

async function sendTurn(backend: string, id: string, content: string, options: Options): Promise<Outcome> {
  const session = lookupChat(id);
  if (!session) return WITHDRAWN;
  if (!canSendChatCommandsNow()) return rejected(OFFLINE);
  const attempt = begin(id, backend, "sending", content, options);
  if (!attempt) return BUSY;
  reach(id, options.submission, "sending");
  try {
    const result = await (options.deliver?.() ?? commands.sendLocalChatMessage(backend, content, localChatTurnSettings(session)));
    if (result.status === "error") return failed(id, attempt, result.error, false);
    const streaming = result.data !== false;
    send(id, { domain: "session", kind: "sendAccepted", ...attempt, streaming });
    if (!streaming) moveRowToQueue(id, backend, content);
    return { kind: "accepted", streaming };
  } catch (error) {
    return failed(id, attempt, error, false, true);
  }
}

async function relaunch(backend: string, id: string, session: ChatSession, content: string, options: Options): Promise<Outcome> {
  // The backend still runs in the checkout the chat left.
  if (!(await doCloseSession(backend, id, { markClosed: false }))) {
    return rejected("The agent running in the old project folder could not be stopped. Try again.");
  }
  // The message can be taken back or held while the old agent closes.
  return owns(id, options.submission) ? startTurn(lookupChat(id) ?? session, id, content, options) : WITHDRAWN;
}

async function sendInRecoveredCheckout(backend: string, id: string, session: ChatSession, content: string, options: Options) {
  const { worktreePath, branch } = associationRecordingTarget(session.association);
  noteRecordingTarget(backend, worktreePath, branch);
  await commands.setLocalChatRecordingWorktree(backend, worktreePath, branch).catch(() => undefined);
  return owns(id, options.submission) ? sendTurn(backend, id, content, options) : WITHDRAWN;
}

async function recoverAndSendTurn(backend: string, id: string, content: string, options: Options): Promise<Outcome> {
  const { submission } = options;
  if (submission === undefined && recoveringTurns.has(id)) return BUSY;
  recoveringTurns.add(id);
  try {
    reach(id, submission, "checkout");
    const before = lookupChat(id);
    const checkout = await resolveSessionCheckout(id);
    const live = lookupChat(id);
    if (!before || !live || !owns(id, submission)) return WITHDRAWN;
    if (phaseOf(live).backend !== backend) return BUSY;
    // The chat's own check may have found the move first, so compare the folders.
    const moved = knownWorkingDir(live) !== knownWorkingDir(before);
    return await sendAfterCheck(backend, live, content, options, checkout, moved);
  } finally {
    recoveringTurns.delete(id);
  }
}

function sendAfterCheck(backend: string, live: ChatSession, content: string, options: Options, checkout: CheckoutResolution | null, moved: boolean) {
  if (checkout?.kind === "unavailable") return refuse(live.id, checkout.reason, options);
  if (moved) return relaunch(backend, live.id, live, content, options);
  if (checkout?.recovered) return sendInRecoveredCheckout(backend, live.id, live, content, options);
  return sendTurn(backend, live.id, content, options);
}

export function sendIdleTurn(backend: string, id: string, content: string, options: Options): Promise<Outcome> {
  const session = lookupChat(id);
  if (!session || !needsCheckoutProbe(session)) return sendTurn(backend, id, content, options);
  return recoverAndSendTurn(backend, id, content, options);
}

export async function sendOrRecoverTurn(backend: string, id: string, content: string, options: Options = {}): Promise<boolean> {
  return isAccepted(await sendIdleTurn(backend, id, content, options));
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
