import { commands } from "../bindings";
import type { CreateLocalChatSessionInput } from "../bindings";
import { useChatStandbyStore } from "../stores/chatStandbyStore";
import { useChatStore } from "../stores/chatStore";
import type { ChatSession } from "../stores/chatStore";
import { gateChatAcceptsSubmission } from "../utils/gateChat";
import { DEFAULT_LOCAL_CHAT_HARNESS } from "../utils/localChatPersistence";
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
    session.association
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
    permission_mode: session.permissionMode ?? "default",
    personality: session.selectedPersonality ?? null,
    ...(session.providerId ? { provider_id: session.providerId } : {}),
    ...(session.discussion ? { read_only: true } : {}),
    // A gate that no longer waits would fail validation; the chat resumes
    // unbound and re-entry rebinds it live.
    ...(session.gate && gateChatAcceptsSubmission(session.gateStatus)
      ? { gate: session.gate }
      : {}),
  };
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
  if (!session || session.gate) return;
  const standbys = useChatStandbyStore.getState();
  const launch = sessionLaunchKey(session);
  const held = standbys.reserved[sessionId];
  // A changed launch gets an id of its own, so the backend can start it
  // while the standby it replaces is still closing.
  const backendSessionId =
    held?.launch === launch
      ? held.backendSessionId
      : newBackendSessionId(sessionId);
  standbys.reserve(sessionId, { backendSessionId, launch });
  const reserved = () =>
    useChatStandbyStore.getState().reserved[sessionId]?.backendSessionId;

  const projectPath =
    knownWorkingDir(session) === null ? await currentProjectPath() : null;
  // Sent, released, or its project left while the path was looked up. The
  // launch is read again: lookups of two requests may answer out of order.
  const current = useChatStore.getState().sessions[sessionId];
  if (!current || reserved() !== backendSessionId) return;
  standbys.reserve(sessionId, {
    backendSessionId,
    launch: sessionLaunchKey(current),
  });
  const stands = await commands
    .prewarmLocalChatSession(
      sessionLaunchInput(
        current,
        backendSessionId,
        knownWorkingDir(current) ?? projectPath
      )
    )
    .then(
      (result) => result.status === "ok" && result.data,
      () => false
    );
  // Released, or its project left, while it started: nothing will take it.
  // A send that took it made it the chat's session; a newer reservation
  // replaces it in the backend.
  if (
    stands &&
    reserved() === undefined &&
    useChatStore.getState().sessions[sessionId]?.backendSessionId !==
      backendSessionId
  ) {
    void commands.releaseLocalChatStandby(sessionId);
  }
}

/**
 * The backend id `sessionId`'s standby was asked for under, if any. The
 * caller creates the chat's session under it; the backend hands the standby
 * over when it fits and starts anew when it does not.
 */
export function takeStandbyId(sessionId: string): string | undefined {
  return useChatStandbyStore.getState().take(sessionId);
}

/** Gives up `sessionId`'s standby when no send will take it. */
export function releaseStandby(sessionId: string): void {
  if (takeStandbyId(sessionId) !== undefined) {
    void commands.releaseLocalChatStandby(sessionId);
  }
}
