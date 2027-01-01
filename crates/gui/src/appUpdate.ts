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

/** What an update needs from the user, if anything. */
export type UpdateRequest = { kind: "install" | "restart"; version: string };

export function updateRequest(status: UpdateStatus): UpdateRequest | null {
  const { available, progress } = status;
  if (progress.state === "waiting" && progress.reason === "open_app") {
    return { kind: "restart", version: progress.version };
  }
  if (!available || isUnfinished(progress)) return null;
  return { kind: "install", version: available.version };
}

const REQUEST_NOTICES = {
  install: "is available. Install it in Settings > Updates.",
  restart: "is ready. Restart Vertebrae in Settings > Updates to install it.",
};

export function noticeUpdateRequest({ kind, version }: UpdateRequest): void {
  noticeOnce(
    `app-update-${kind}-${version}`,
    `Vertebrae ${version} ${REQUEST_NOTICES[kind]}`,
    "info"
  );
}

/**
 * Close the app for its update, and let the daemon open it again. It stays open
 * when work could not be saved, or when the daemon cannot install now.
 */
export async function restartForUpdate(): Promise<void> {
  try {
    await flushChatWorkspacePersistence();
  } catch (error) {
    throw new Error(
      `Your open tabs and drafts could not be saved: ${errorMessage(error)}`
    );
  }
  await unwrapCommand(commands.closeAppForUpdate());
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
 * tell the user what is left to do. This never relaunches the app.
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
