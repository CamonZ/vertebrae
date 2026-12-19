import { optionalPhase, phaseOf } from "../chat/chatSession";
import { useUIStore } from "../stores/uiStore";
import { commands } from "../bindings";
import type { CreateLocalChatSessionInput, PermissionMode } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import type { ChatSession } from "../stores/chatStore";
import { gateChatAcceptsSubmission } from "../utils/gateChat";
import { DEFAULT_LOCAL_CHAT_HARNESS } from "../utils/localChatPersistence";
import { harnessPermissionMode } from "../utils/permissionMode";
import { associationRecordingTarget } from "./useChatAssociation";

/**
 * What starts `session`'s backend session, without a first turn. A session
 * standing by is taken only when this is unchanged at the first send.
 */
export function sessionLaunchInput(
  session: ChatSession,
  backendSessionId: string,
  workingDir: string | null
): CreateLocalChatSessionInput {
  const { worktreePath, branch } = associationRecordingTarget(
    governingChat(session).association
  );
  const speedTier = session.selectedSpeedTier ?? null;
  return {
    harness: session.harness ?? DEFAULT_LOCAL_CHAT_HARNESS,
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
    ...(speedTier ? { speed_tier: speedTier } : {}),
    permission_mode: sessionPermissionMode(session),
    personality: session.selectedPersonality ?? null,
    ...(session.providerId ? { provider_id: session.providerId } : {}),
    ...(session.discussion ? { discussion: true } : {}),
    // A gate that no longer waits would fail validation; the chat resumes
    // unbound and re-entry rebinds it live.
    ...(session.gate && gateChatAcceptsSubmission(session.gateStatus)
      ? { gate: session.gate }
      : {}),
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
  return session.discussion?.worktreePath ?? session.projectPath ?? null;
}

/** The open project's path, for a session that does not say where it runs. */
export async function currentProjectPath(): Promise<string | null> {
  const result = await commands.getCurrentProjectPath();
  return (result.status === "ok" && result.data) || null;
}

export function newBackendSessionId(sessionId: string): string {
  return `local-${sessionId}-${Date.now()}`;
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

/**
 * Asks the backend to have `sessionId`'s backend session stand by while the
 * user is still writing, so the first send does not wait for the provider
 * process. The backend decides whether the harness gains from it, replaces a
 * standby whose launch changed, and gives up one nobody takes.
 */
export async function standBy(sessionId: string): Promise<void> {
  const session = useChatStore.getState().sessions[sessionId];
  // A gate chat binds its waiting execution when it starts.
  if (!session || session.gate || phaseOf(session).backend) return;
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
  const reserved = () =>
    useUIStore.getState().connection.reserved[sessionId];

  const workingDir = knownWorkingDir(session);
  let projectPath: string | null = null;
  try {
    if (workingDir === null) projectPath = await currentProjectPath();
  } catch {
    if (reserved() === reservation) releaseStandby(sessionId);
    return;
  }

  // A send, release, or newer request can retire this lookup.
  if (reserved() !== reservation) return;
  const stands = await commands
    .prewarmLocalChatSession(
      sessionLaunchInput(session, backendSessionId, workingDir ?? projectPath)
    )
    .then(
      (result) => result.status === "ok" && result.data,
      () => false
    );
  // A decline can happen before the pool sees the new launch, leaving the
  // previous standby in place. Only the current request may give it up.
  if (!stands && reserved() === reservation) {
    releaseStandby(sessionId);
  } else if (
    stands &&
    reserved() === undefined &&
    optionalPhase(useChatStore.getState().sessions[sessionId])?.backend !==
      backendSessionId
  ) {
    // Released, or its project left, while it started.
    await releaseBackendStandby(sessionId);
  }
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
