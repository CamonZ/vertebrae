import { invoke } from "@tauri-apps/api/core";
import { commands, type UpdateProgress, type UpdateStatus } from "./bindings";
import { flushChatWorkspacePersistence } from "./chat/chatWorkspacePersistence";
import { errorMessage, unwrapCommand } from "./query/commandResult";
import { noticeOnce } from "./utils/applicationNotice";

/** Whether the update still goes on, so no other one can start. */
export function isUnfinished(progress: UpdateProgress): boolean {
  switch (progress.state) {
    case "downloading":
    case "waiting":
    case "installing":
      return true;
    case "none":
    case "installed":
    case "failed":
    case "rolled_back":
    case "held":
      return false;
  }
}

/** The version the user can install now, if any. */
export function offeredVersion({ available, progress }: UpdateStatus): string | null {
  return available && !isUnfinished(progress) ? available.version : null;
}

/** The installed version that this app has to restart for, if any. */
export function restartVersion({ progress }: UpdateStatus): string | null {
  return progress.state === "waiting" && progress.reason === "open_app"
    ? progress.version
    : null;
}

/** Why the last update did not succeed, unless its version runs by now. */
export function updateFailure({ version, progress }: UpdateStatus): string | null {
  if (progress.state === "held") {
    return `Vertebrae ${progress.version} is installed, but did not prove to work: ${progress.reason}.`;
  }
  if (progress.state !== "failed" && progress.state !== "rolled_back") return null;
  if (progress.version === version) return null;

  const outcome =
    progress.state === "failed"
      ? "nothing was installed"
      : "the previous version was restored";
  return `The update to ${progress.version} failed, and ${outcome}: ${progress.reason}.`;
}

/**
 * Close the app, which the daemon then opens again as the installed version. It
 * stays open when work could not be saved.
 */
export async function restartForUpdate(): Promise<void> {
  try {
    await flushChatWorkspacePersistence();
  } catch (error) {
    throw new Error(
      `Your open tabs and drafts could not be saved: ${errorMessage(error)}`
    );
  }
  await unwrapCommand(commands.quitApplication());
}

export interface UpdateRecoveryNotice {
  transaction_id: string;
  phase: string;
  message: string;
  recovery_steps: string[];
}

export interface ReconcileUpdateOptions {
  expectedVersion?: string | null;
  workspaceRestored?: boolean;
  ipcConnected?: boolean;
}

/**
 * Finish what an updater from before daemon-managed updates left behind, and
 * tell the user what is left to do, or that a daemon of another release runs.
 * This never relaunches the app.
 */
export async function reconcileUpdateAfterRestart(
  options: ReconcileUpdateOptions = {}
): Promise<UpdateRecoveryNotice | null> {
  try {
    const notice = await invoke<UpdateRecoveryNotice | null>(
      "reconcile_update_after_restart",
      {
        expectedVersion: options.expectedVersion ?? null,
        workspaceRestored: options.workspaceRestored ?? true,
        ipcConnected: options.ipcConnected ?? true,
      }
    );
    if (!notice) return null;

    noticeOnce(
      `update-recovery-${notice.transaction_id}`,
      [notice.message, ...notice.recovery_steps].join(" "),
      "warning"
    );
    return notice;
  } catch {
    return null;
  }
}
