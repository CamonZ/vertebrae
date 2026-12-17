import { commands, type LocalChatSessionError, type Result } from "../bindings";
import { useChatStore, lookupChat, type ChatSession, type ChatStore, type LocalChatLifecycle } from "../stores/chatStore";
import { phaseOf, type PhaseEvent } from "../stores/sessionPhase";
import { getConnectionGeneration, getProjectScopeGeneration } from "../stores/projectSelection";
import { localChatCapabilities } from "../components/ChatWindow/chatHelpers";
import { pendingAcpHistory } from "../utils/acpTranscriptPersistence";
import { flushPendingLocalChatText } from "../utils/localChatTextBatch";
import { commandErrorMessage, isSessionNotFoundError } from "../utils/localChatCommandError";
import {
  currentProjectPath,
  knownWorkingDir,
  newBackendSessionId,
  sessionLaunchInput,
  sessionPermissionMode,
  takeStandbyId
} from "./localChatLaunch";
import { forgetRecordingTarget, noteRecordingTarget } from "./useChatAssociation";
import { inferSessionTitleInBackground } from "./localChatTitles";

const now = () => new Date().toISOString();
const store = useChatStore.getState;
const send = (id: string, event: PhaseEvent) => store().dispatch(id, event);
export const currentBackendSessionId = (id: string) => lookupChat(id)?.backendSessionId ?? null;
export const currentActiveTurnLocalId = (id: string) => lookupChat(id)?.activeTurn?.localId ?? null;

// Gate and pane callers still pass their legacy action bundle. Only the close disposition varies.
type LegacyActions = Partial<ChatStore> & {
  getBackendSessionId?: typeof currentBackendSessionId;
  getActiveTurnLocalId?: typeof currentActiveTurnLocalId;
};
type Delivery = () => Promise<Result<boolean | null, LocalChatSessionError>>;
type Options = { addUserMessage?: boolean; deliver?: Delivery };
type Attempt = { backend: string; localId: string };
function begin(id: string, backend: string, mode: "sending" | "starting" | "resuming", text: string | null, echo: boolean) {
  const attempt = { backend, localId: crypto.randomUUID() };
  return send(id, { domain: "session", kind: "sendStarted", ...attempt, mode, text, echo, timestamp: now() }) ? attempt : null;
}
function failed(id: string, attempt: Attempt, error: unknown, launch: boolean) {
  const changed = send(id, {
    domain: "session",
    kind: "sendFailed",
    ...attempt,
    error: commandErrorMessage(error),
    launch,
    detach: launch || isSessionNotFoundError(error),
    timestamp: now()
  });
  if (changed && launch) forgetRecordingTarget(attempt.backend);
  return false;
}
function missingHistory(s: ChatSession) {
  return (
    s.harness === "acp" &&
    !s.providerResumeId &&
    (s.messages.some((m) => m.kind === "assistant") || (s.messageCount ?? 0) > s.messages.length)
  );
}
export async function doStartSession(
  session: ChatSession,
  id: string,
  _legacy?: LegacyActions,
  prompt?: string,
  options: Options = {}
) {
  const recovery = session.harness === "acp" && pendingAcpHistory(id);
  if (recovery) {
    const generation = getConnectionGeneration();
    await recovery;
    const latest = lookupChat(id);
    if (!latest || latest.backendSessionId || generation !== getConnectionGeneration()) return false;
    session = latest;
  }
  if (missingHistory(session)) {
    store().addMessage(id, {
      kind: "error",
      message: "This ACP conversation has no saved adapter session. Start a new chat to continue.",
      timestamp: now()
    });
    return false;
  }
  return launch(session, id, prompt || null, options.addUserMessage !== false);
}
function create(s: ChatSession, backend: string, dir: string | null, text: string | null) {
  const input = sessionLaunchInput(s, backend, dir);
  noteRecordingTarget(backend, input.recording_worktree ?? null, input.recording_branch ?? null);
  return commands.createLocalChatSession({ ...input, initial_prompt: text });
}
function launchAttempt(s: ChatSession, id: string, text: string | null, echo: boolean) {
  return begin(id, takeStandbyId(id) ?? newBackendSessionId(id), s.providerResumeId ? "resuming" : "starting", text, echo);
}
function pending(id: string, attempt: Attempt) {
  return lookupChat(id)?.phase?.command === attempt.localId;
}
async function launch(s: ChatSession, id: string, text: string | null, echo: boolean) {
  const attempt = launchAttempt(s, id, text, echo);
  if (!attempt) return false;
  const generation = getProjectScopeGeneration();
  try {
    const dir = knownWorkingDir(s) ?? (await currentProjectPath());
    if (!pending(id, attempt)) return false;
    const result = await create(s, attempt.backend, dir, text);
    if (result.status === "error") return failed(id, attempt, result.error, true);
    const accepted = send(id, { domain: "session", kind: "sendAccepted", ...attempt, streaming: !!text });
    if (accepted && generation === getProjectScopeGeneration()) inferSessionTitleInBackground(s, echo ? text : null, dir);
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
    permission_mode: sessionPermissionMode(s)
  };
}
export async function doSendMessage(backend: string, id: string, content: string, _legacy?: LegacyActions, options: Options = {}) {
  const session = lookupChat(id);
  if (!session) return false;
  const attempt = begin(id, backend, "sending", content, options.addUserMessage !== false);
  if (!attempt) return false;
  try {
    const result = await (options.deliver?.() ?? commands.sendLocalChatMessage(backend, content, localChatTurnSettings(session)));
    if (result.status === "error") return failed(id, attempt, result.error, false);
    const streaming = result.data !== false;
    send(id, { domain: "session", kind: "sendAccepted", ...attempt, streaming });
    return streaming;
  } catch (error) {
    return failed(id, attempt, error, false);
  }
}
export async function deliverLocalChatTurn(id: string, content: string) {
  const s = lookupChat(id);
  if (!s) return false;
  const options = { addUserMessage: false };
  return s.backendSessionId
    ? doSendMessage(s.backendSessionId, id, content, undefined, options)
    : doStartSession(s, id, undefined, content, options);
}
function ready(s: ChatSession, resume: boolean) {
  const p = phaseOf(s);
  return (p.kind === "idle" || (resume && p.kind === "error")) && (!s.queuePaused || resume) && !p.delivery && !p.steering;
}
export async function flushNextQueuedMessage(id: string, resume = false): Promise<boolean> {
  const s = lookupChat(id),
    content = s?.queuedMessages?.[0];
  if (!s || !content || !ready(s, resume)) return false;
  if (!localChatCapabilities(s.harness).recoverQueue) {
    store().dispatch(id, { domain: "runtime", kind: "shift" });
    return deliverLocalChatTurn(id, content);
  }
  return deliverQueued(s, id, content);
}
async function deliverQueued(s: ChatSession, id: string, content: string) {
  const request = {};
  send(id, { domain: "session", kind: "queueDelivery", request });
  let delivered = false;
  try {
    delivered = await deliverLocalChatTurn(id, content);
    return delivered;
  } finally {
    const released = send(id, { domain: "session", kind: "queueSettled", request, revision: s.queueRevision, content, delivered });
    if (released && delivered) void flushNextQueuedMessage(id);
  }
}
export async function steerLocalChatTurn(id: string, backend: string, turnId: string, content: string) {
  const generation = getConnectionGeneration();
  const request = {};
  if (!send(id, { domain: "session", kind: "steeringStarted", backend, turnId, request }))
    throw new Error("The turn changed or another steering message is pending");
  let delivered: string | null = null;
  try {
    const result = await commands.steerLocalChatTurn(backend, turnId, content);
    if (result.status === "error")
      throw new Error("SendFailed" in result.error ? result.error.SendFailed : "The chat session has ended");
    delivered = result.data;
    return delivered;
  } finally {
    const current = generation === getConnectionGeneration();
    const released = send(id, { domain: "session", kind: "steeringSettled", request, turnId: current ? delivered : null });
    if (current && released) void flushNextQueuedMessage(id);
  }
}
type CloseOptions = {
  expectedActiveTurnLocalId?: string;
  failureLifecycle?: LocalChatLifecycle;
  preserveInterrupted?: boolean;
  interruptTurnId?: string | null | undefined;
  markClosed?: boolean;
};
export async function doCloseSession(backend: string, id: string | null, legacy?: LegacyActions, options: CloseOptions = {}) {
  flushPendingLocalChatText();
  const owns = (key: string | null): key is string => !!key && currentBackendSessionId(key) === backend;
  if (owns(id)) send(id, { domain: "session", kind: "closing" });
  try {
    const result = await commands.closeLocalChatSession(backend);
    if (result.status === "error" && !isSessionNotFoundError(result.error)) throw new Error(commandErrorMessage(result.error));
    if (owns(id)) finishClose(id, legacy, options);
    return true;
  } catch (error) {
    if (owns(id)) restoreClose(id, error, options);
    return false;
  }
}
function finishClose(id: string, legacy: LegacyActions | undefined, options: CloseOptions) {
  const closed = options.markClosed ?? legacy?.markSessionClosed === store().markSessionClosed;
  if (closed) store().markSessionClosed(id);
  else
    send(id, { domain: "session", kind: "sessionClosed", closed: false, interrupt: !!options.preserveInterrupted, timestamp: now() });
}
function restoreClose(id: string, error: unknown, options: CloseOptions) {
  const expected = options.expectedActiveTurnLocalId;
  if (!expected) {
    store().setSessionLifecycle(id, "error", commandErrorMessage(error));
    return;
  }
  const turn = currentActiveTurnLocalId(id);
  if (!turn) store().setSessionLifecycle(id, "idle");
  else if (turn === expected) {
    store().restoreActiveTurn(id, expected);
    store().setSessionLifecycle(id, options.failureLifecycle ?? "streaming");
  }
}
