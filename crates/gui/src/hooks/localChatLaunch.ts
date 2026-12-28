import { isReviewEdit, optionalPhase, phaseOf } from "../chat/chatSession";
import { useUIStore } from "../stores/uiStore";
import { commands } from "../bindings";
import type { CreateLocalChatSessionInput, PermissionMode } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import type { ChatSession } from "../stores/chatStore";
import { gateChatAcceptsSubmission } from "../utils/gateChat";
import { harnessPermissionMode } from "../utils/permissionMode";
import { readRecord } from "../utils/chatAssociation/state";
import { resolveSessionCheckout } from "./localChatCheckout";
import { associationRecordingTarget } from "./useChatAssociation";

function optionalSessionLaunchFields(
  session: ChatSession
): Partial<CreateLocalChatSessionInput> {
  return {
    ...(session.selectedSpeedTier
      ? { speed_tier: session.selectedSpeedTier }
      : {}),
    ...(session.providerId ? { provider_id: session.providerId } : {}),
    ...(session.discussion ? { discussion: true } : {}),
    ...(isReviewEdit(session) ? { edit: true } : {}),
    ...(session.gate?.project_id ? { project_id: session.gate.project_id } : {}),
    // A gate that no longer waits would fail validation; the chat resumes
    // unbound and re-entry rebinds it live.
    ...(session.gate && gateChatAcceptsSubmission(session.gateStatus)
      ? { gate: session.gate }
      : {}),
  };
}

/**
 * What starts `session`'s backend session, without a first turn. A session
 * standing by is taken only when this is unchanged at the first send.
 */
export function sessionLaunchInput(
  session: ChatSession,
  backendSessionId: string,
  workingDir: string | null
): CreateLocalChatSessionInput {
  const { association } = governingChat(session);
  const { worktreePath, branch } = associationRecordingTarget(association);
  const { review } = readRecord(association);
  return {
    harness: session.harness,
    backend_session_id: backendSessionId,
    chat_session_id: session.id,
    recording_worktree: worktreePath,
    recording_branch: branch,
    working_dir: workingDir,
    initial_prompt: null,
    provider_resume_id: session.providerResumeId,
    // A resumed conversation switches to the selected model and effort in
    // place; no selection keeps the conversation's own.
    model_id: session.selectedModelId ?? null,
    reasoning_effort: session.selectedReasoningEffort ?? null,
    permission_mode: sessionPermissionMode(session),
    personality: session.selectedPersonality ?? null,
    ...optionalSessionLaunchFields(session),
    ...(review && { review }),
  };
}

export function governingChat(session: ChatSession): ChatSession {
  const parentChatId = session.discussion?.parentChatId;
  const sessions: Partial<Record<string, ChatSession>> =
    useChatStore.getState().sessions;

  return (parentChatId && sessions[parentChatId]) || session;
}

export function sessionPermissionMode(session: ChatSession): PermissionMode {
  const governing = governingChat(session);

  return governing === session
    ? (session.permissionMode ?? "default")
    : harnessPermissionMode(session.harness, governing.permissionMode);
}

/** Where `session`'s backend session runs, when the session says. */
export function knownWorkingDir(session: ChatSession): string | null {
  const record = readRecord(session.association);
  return session.discussion?.worktreePath ?? (record.selectedWorktree ? record.worktreePath : null) ?? session.projectPath ?? null;
}

/** The open project's path, for a session that does not say where it runs. */
export async function currentProjectPath(): Promise<string | null> {
  const result = await commands.getCurrentProjectPath();
  return (result.status === "ok" && result.data) || null;
}

export function newBackendSessionId(sessionId: string): string {
  return `local-${sessionId}-${String(Date.now())}`;
}

/**
 * What decides whether a session standing by still fits `session`: it is
 * started again, under a new id, when this changes.
 */
export function sessionLaunchKey(session: ChatSession): string {
  return JSON.stringify(
    sessionLaunchInput(session, "", knownWorkingDir(session))
  );
}

function reserveStandby(sessionId: string, session: ChatSession) {
  const standbys = useUIStore.getState();
  const launch = sessionLaunchKey(session);
  const held = standbys.connection.reserved[sessionId];
  // A changed launch gets an id of its own, so the backend can start it
  // while the standby it replaces is still closing.
  const backendSessionId =
    held?.launch === launch
      ? held.backendSessionId
      : newBackendSessionId(sessionId);
  const reservation = { backendSessionId, launch };
  standbys.reserve(sessionId, reservation);
  return { backendSessionId, reservation };
}

async function prewarmStandby(
  input: CreateLocalChatSessionInput
): Promise<boolean> {
  return commands.prewarmLocalChatSession(input).then(
    (result) => result.status === "ok" && result.data,
    () => false
  );
}

async function reconcileStandby(
  sessionId: string,
  backendSessionId: string,
  reservation: { backendSessionId: string; launch: string },
  stands: boolean
): Promise<void> {
  const current = useUIStore.getState().connection.reserved[sessionId];
  // A decline can happen before the pool sees the new launch, leaving the
  // previous standby in place. Only the current request may give it up.
  if (!stands && current === reservation) {
    releaseStandby(sessionId);
    return;
  }
  const session: ChatSession | undefined =
    useChatStore.getState().sessions[sessionId];
  if (
    stands &&
    current === undefined &&
    optionalPhase(session)?.backend !== backendSessionId
  ) {
    // Released, or its project left, while it started.
    await releaseBackendStandby(sessionId);
  }
}

async function lookupProjectPath(): Promise<{ ok: true; workingDir: string | null } | { ok: false }> {
  try {
    return { ok: true, workingDir: await currentProjectPath() };
  } catch {
    return { ok: false };
  }
}

async function resolveStandbyTarget(
  sessionId: string,
  session: ChatSession,
  workingDir: string | null
): Promise<{ session: ChatSession; workingDir: string | null } | null> {
  const checkout = await resolveSessionCheckout(sessionId, workingDir);
  if (checkout?.kind === "unavailable") return null;
  if (checkout?.kind === "ok" && checkout.recovered) {
    return {
      session: checkout.session,
      workingDir: knownWorkingDir(checkout.session) ?? workingDir,
    };
  }
  return { session, workingDir };
}

async function finishStandby(
  sessionId: string,
  session: ChatSession,
  workingDir: string | null,
  backendSessionId: string,
  reservation: { backendSessionId: string; launch: string }
): Promise<void> {
  const reserved = () => useUIStore.getState().connection.reserved[sessionId];
  let activeSession = session;
  let effectiveDir = workingDir;
  if (typeof commands.resolveChatCheckout === "function") {
    const target = await resolveStandbyTarget(sessionId, activeSession, effectiveDir);
    if (reserved() !== reservation) return;
    if (!target) {
      releaseStandby(sessionId);
      return;
    }
    activeSession = target.session;
    effectiveDir = target.workingDir;
  }
  const stands = await prewarmStandby(
    sessionLaunchInput(activeSession, backendSessionId, effectiveDir)
  );
  await reconcileStandby(sessionId, backendSessionId, reservation, stands);
}

/**
 * Asks the backend to have `sessionId`'s backend session stand by while the
 * user is still writing, so the first send does not wait for the provider
 * process. The backend decides whether the harness gains from it, replaces a
 * standby whose launch changed, and gives up one nobody takes.
 */
export async function standBy(sessionId: string): Promise<void> {
  const sessions: Partial<Record<string, ChatSession>> =
    useChatStore.getState().sessions;
  const session = sessions[sessionId];
  // A gate chat binds its waiting execution when it starts.
  if (!session || session.gate || phaseOf(session).backend) return;
  const { backendSessionId, reservation } = reserveStandby(sessionId, session);
  const reserved = () => useUIStore.getState().connection.reserved[sessionId];

  let workingDir = knownWorkingDir(session);
  if (workingDir === null) {
    const looked = await lookupProjectPath();
    if (reserved() !== reservation) return;
    if (!looked.ok) {
      releaseStandby(sessionId);
      return;
    }
    workingDir = looked.workingDir;
  }

  await finishStandby(sessionId, session, workingDir, backendSessionId, reservation);
}

/**
 * The backend id `sessionId`'s standby was asked for under, if any. The
 * caller creates the chat's session under it; the backend hands the standby
 * over when it fits and starts anew when it does not.
 */
export function takeStandbyId(sessionId: string): string | undefined {
  return useUIStore.getState().take(sessionId);
}

/** Gives up `sessionId`'s standby when no send will take it. */
export function releaseStandby(sessionId: string): void {
  if (takeStandbyId(sessionId) !== undefined) {
    void releaseBackendStandby(sessionId);
  }
}

async function releaseBackendStandby(sessionId: string): Promise<void> {
  try {
    const result = await commands.releaseLocalChatStandby(sessionId);
    if (result.status === "error") {
      console.warn("Could not release chat standby", result.error);
    }
  } catch (error) {
    console.warn("Could not release chat standby", error);
  }
}
