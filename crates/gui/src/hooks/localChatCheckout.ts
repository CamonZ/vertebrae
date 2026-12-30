import { useEffect, useRef, useState } from "react";
import { commands, type AssociationWorktree, type ChatCheckoutStatus } from "../bindings";
import { optionalPhase, phaseOf } from "../chat/chatSession";
import { lookupChat, useChatStore, type ChatSession } from "../stores/chatStore";
import { readRecord, type AssociationRecord } from "../utils/chatAssociation/state";
import { currentProjectPath, knownWorkingDir, releaseStandby } from "./localChatLaunch";

export type CheckoutResolution =
  | { kind: "ok"; session: ChatSession; recovered: boolean; workingDirChanged: boolean }
  | { kind: "unavailable"; reason: string };

function isPendingOwnLaunch(
  phase: ReturnType<typeof phaseOf>,
  allowPendingLaunch?: string
): boolean {
  return (
    Boolean(allowPendingLaunch) &&
    (phase.kind === "starting" || phase.kind === "resuming") &&
    phase.command === allowPendingLaunch &&
    (!phase.turn || phase.turn.localId === allowPendingLaunch) &&
    !phase.compacting &&
    !phase.delivery &&
    !phase.steering
  );
}

export function isCheckoutRecoverable(
  session: ChatSession,
  allowPendingLaunch?: string
): boolean {
  const phase = phaseOf(session);
  if (isPendingOwnLaunch(phase, allowPendingLaunch)) return true;
  return (
    ["idle", "closed", "error"].includes(phase.kind) &&
    !phase.turn &&
    !phase.compacting &&
    !phase.command &&
    !phase.delivery &&
    !phase.steering
  );
}

export function needsCheckoutProbe(session: ChatSession): boolean {
  if (session.discussion || typeof commands.resolveChatCheckout !== "function") {
    return false;
  }
  return Boolean(session.projectPath || readRecord(session.association).worktreePath);
}

function recoveredAssociation(
  session: ChatSession,
  worktree: AssociationWorktree | null
): AssociationRecord {
  const previous = readRecord(session.association);
  const removedPath = previous.worktreePath;
  const next: AssociationRecord = {
    ...previous,
    worktreePath: worktree?.path ?? null,
    branch: worktree?.branch ?? null,
    awaitingWorktree: null,
    recentWorktrees: removedPath
      ? previous.recentWorktrees.filter((entry) => entry.path !== removedPath)
      : previous.recentWorktrees,
  };
  delete next.selectedWorktree;
  delete next.freshProvider;
  delete next.review;
  if (worktree) {
    next.defaultWorktree = true;
    next.repositoryRoot = worktree.path;
  } else {
    delete next.defaultWorktree;
    delete next.repositoryRoot;
  }
  return next;
}

/** An answer older than this may describe a folder that has since gone. */
const SHARED_PROBE_MS = 1_000;
const probes = new Map<string, { key: string; at: number; status: Promise<ChatCheckoutStatus | null> }>();

/** The window's own check and a send often ask at once; one request answers both. */
function shareProbe(sessionId: string, projectRoot: string | null, worktreePath: string | null) {
  const key = JSON.stringify([projectRoot, worktreePath]);
  const running = probes.get(sessionId);
  if (running?.key === key && performance.now() - running.at < SHARED_PROBE_MS) return running.status;
  const status = probeCheckout(projectRoot, worktreePath).finally(() => {
    if (probes.get(sessionId)?.status === status) probes.delete(sessionId);
  });
  probes.set(sessionId, { key, at: performance.now(), status });
  return status;
}

async function probeCheckout(
  projectRoot: string | null,
  worktreePath: string | null
): Promise<ChatCheckoutStatus | null> {
  if (typeof commands.resolveChatCheckout !== "function") return null;
  try {
    return await commands.resolveChatCheckout(projectRoot, worktreePath);
  } catch {
    return null;
  }
}

function unchanged(session: ChatSession): CheckoutResolution {
  return { kind: "ok", session, recovered: false, workingDirChanged: false };
}

function applyRecovery(
  sessionId: string,
  live: ChatSession,
  worktree: AssociationWorktree | null,
  allowPendingLaunch?: string
): CheckoutResolution {
  if (!isCheckoutRecoverable(live, allowPendingLaunch)) return unchanged(live);
  const beforeDir = knownWorkingDir(live);
  releaseStandby(sessionId);
  useChatStore
    .getState()
    .setSessionAssociation(sessionId, recoveredAssociation(live, worktree));
  const updated = lookupChat(sessionId) ?? live;
  return {
    kind: "ok",
    session: updated,
    recovered: true,
    workingDirChanged: beforeDir !== knownWorkingDir(updated),
  };
}

function resolveProjectRoot(
  session: ChatSession,
  knownProjectRoot?: string | null
): Promise<string | null> {
  if (session.projectPath) return Promise.resolve(session.projectPath);
  if (knownProjectRoot !== undefined) return Promise.resolve(knownProjectRoot);
  return currentProjectPath();
}

function applyCheckoutStatus(
  sessionId: string,
  live: ChatSession,
  status: ChatCheckoutStatus,
  allowPendingLaunch?: string
): CheckoutResolution {
  switch (status.kind) {
    case "valid":
    case "inconclusive":
      return unchanged(live);
    case "project_unavailable":
      return { kind: "unavailable", reason: status.reason };
    case "recovered_to_project_root":
      return applyRecovery(sessionId, live, status.worktree, allowPendingLaunch);
  }
}

function isStaleCheckout(
  session: ChatSession,
  live: ChatSession,
  status: ChatCheckoutStatus | null
): status is null {
  return (
    !status ||
    live.association !== session.association ||
    live.projectPath !== session.projectPath
  );
}

/**
 * Verifies the conversation's worktree and configured project root.
 * Leaves valid checkouts, inconclusive/denied probes, and in-flight turns alone.
 * Automatically recovers to the configured project root on confirmed removal,
 * or reports an actionable error if the project directory is also unavailable.
 */
export async function resolveSessionCheckout(
  sessionId: string,
  knownProjectRoot?: string | null,
  options?: { allowPendingLaunch?: string }
): Promise<CheckoutResolution | null> {
  const session = lookupChat(sessionId);
  if (!session) return null;
  if (session.discussion || typeof commands.resolveChatCheckout !== "function") {
    return unchanged(session);
  }

  const projectRoot = await resolveProjectRoot(session, knownProjectRoot);
  const worktreePath = readRecord(session.association).worktreePath;
  if (!projectRoot && !worktreePath) return unchanged(session);

  const status = await shareProbe(sessionId, projectRoot, worktreePath);
  const live = lookupChat(sessionId);
  if (!live) return null;
  if (isStaleCheckout(session, live, status)) return unchanged(live);
  return applyCheckoutStatus(sessionId, live, status, options?.allowPendingLaunch);
}

export function useCheckoutRecovery(
  sessionId: string,
  session: ChatSession | null,
  closeIdleBackend: () => void
): string | null {
  const [error, setError] = useState<string | null>(null);
  const [revision, setRevision] = useState(0);
  const closeRef = useRef(closeIdleBackend);
  closeRef.current = closeIdleBackend;

  const projectPath = session?.projectPath ?? null;
  const record = readRecord(session?.association);
  const worktreePath = record.worktreePath;
  const selectedWorktree = Boolean(record.selectedWorktree);
  const isDiscussion = Boolean(session?.discussion);
  const recoverable = session ? isCheckoutRecoverable(session) : false;

  useEffect(() => {
    const onFocus = () => {
      setRevision((n) => n + 1);
    };
    window.addEventListener("focus", onFocus);
    return () => {
      window.removeEventListener("focus", onFocus);
    };
  }, []);

  useEffect(() => {
    if (!sessionId || isDiscussion || !recoverable) return;
    let active = true;
    void resolveSessionCheckout(sessionId).then((resolution) => {
      if (!active || !resolution) return;
      if (resolution.kind === "unavailable") {
        setError(resolution.reason);
        return;
      }
      setError(null);
      if (
        resolution.recovered &&
        resolution.workingDirChanged &&
        optionalPhase(resolution.session)?.backend
      ) {
        closeRef.current();
      }
    });
    return () => {
      active = false;
    };
  }, [sessionId, projectPath, worktreePath, selectedWorktree, isDiscussion, recoverable, revision]);

  return error;
}
