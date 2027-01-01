import { invoke } from "@tauri-apps/api/core";
import {
  commands,
  type LocalBackendAdoptionResult,
  type LocalBackendUpdateStatus,
} from "./bindings";
import { errorMessage, unwrapCommand } from "./query/commandResult";
import {
  useLocalBackendUpdateStore,
  type BackendManagement,
  type BackendUpdateChannel,
  type LocalBackendUpdateDiagnostic,
  type LocalBackendUpdateInfo,
  type LocalBackendUpdateResult,
} from "./stores/localBackendUpdateStore";
import { noticeOnce } from "./utils/applicationNotice";

export const CHECK_INTERVAL_MS = 15 * 60 * 1000;

export async function applyApprovedLocalBackendUpdate(
  update: LocalBackendUpdateInfo
): Promise<LocalBackendUpdateResult | null> {
  useLocalBackendUpdateStore.setState({ apply: { status: "applying" } });

  try {
    const result = await invoke<LocalBackendUpdateResult>(
      "apply_approved_local_backend_update",
      {
        approved: true,
        channel: update.channel,
        version: update.version,
        build: update.build,
        imageRef: update.imageRef,
      }
    );
    useLocalBackendUpdateStore.setState({
      update: null,
      currentVersion: result.version,
      currentBuild: result.build,
      currentImageRef: result.image_ref ?? result.imageRef,
      currentImageCreatedAt: result.generated_at ?? result.generatedAt ?? null,
      apply: { status: "success", result },
    });
    return result;
  } catch (reason) {
    const message = updateCheckErrorMessage(reason);
    useLocalBackendUpdateStore.setState({ apply: { status: "error", message } });
    return null;
  }
}

export interface LocalBackendUpdateCheck {
  management: BackendManagement;
  configured: boolean;
  channel: BackendUpdateChannel | null;
  currentVersion: string | null;
  currentBuild: string | null;
  currentImageRef: string | null;
  currentImageCreatedAt: string | null;
  update: LocalBackendUpdateInfo | null;
  adoptionMessage: string | null;
  diagnostic: LocalBackendUpdateDiagnostic | null;
  error: string | null;
}

/** A backend without the field was configured before adoption existed. */
function backendManagement(
  management: string | undefined,
  configured: boolean
): BackendManagement {
  switch (management) {
    case "managed_local":
    case "adoptable_legacy":
    case "adoption_recovery_required":
    case "external":
    case "not_configured":
      return management;
    case undefined:
      return configured ? "managed_local" : "not_configured";
    default:
      return "not_configured";
  }
}

function backendUpdateChannel(
  channel: string | null | undefined
): BackendUpdateChannel | null {
  return channel === "master" || channel === "release" ? channel : null;
}

function offeredBackendUpdate(
  status: LocalBackendUpdateStatus
): LocalBackendUpdateInfo | null {
  const latest = status.latest;
  const channel = backendUpdateChannel(status.channel);
  if (!status.available || !latest || !channel) return null;
  return {
    channel,
    currentImageRef: status.current_image_ref ?? "unknown",
    currentImageCreatedAt: status.current_generated_at ?? null,
    version: latest.version,
    build: latest.build,
    imageRef: latest.image_ref,
    generatedAt: latest.generated_at ?? null,
  };
}

const UNKNOWN_BACKEND: Omit<LocalBackendUpdateCheck, "error"> = {
  management: "not_configured",
  configured: true,
  channel: null,
  currentVersion: null,
  currentBuild: null,
  currentImageRef: null,
  currentImageCreatedAt: null,
  update: null,
  adoptionMessage: null,
  diagnostic: null,
};

export async function checkLocalBackendUpdate(): Promise<LocalBackendUpdateCheck> {
  try {
    const status = await unwrapCommand(commands.checkLocalBackendUpdate());
    return {
      management: backendManagement(status.management, status.configured),
      configured: status.configured,
      channel: backendUpdateChannel(status.channel),
      currentVersion: status.current_version ?? null,
      currentBuild: status.current_build ?? null,
      currentImageRef: status.current_image_ref,
      currentImageCreatedAt: status.current_generated_at ?? null,
      update: offeredBackendUpdate(status),
      adoptionMessage: status.adoption_message ?? null,
      diagnostic: status.diagnostic ?? null,
      error: null,
    };
  } catch (reason) {
    return { ...UNKNOWN_BACKEND, error: updateCheckErrorMessage(reason) };
  }
}

let localBackendRequestGeneration = 0;
let localBackendAdoptionInFlight = false;

function beginLocalBackendRead(): number {
  localBackendRequestGeneration += 1;
  return localBackendRequestGeneration;
}

function canCommitLocalBackendRead(
  generation: number,
  allowDuringAdoption = false
): boolean {
  return (
    generation === localBackendRequestGeneration &&
    (allowDuringAdoption || !localBackendAdoptionInFlight)
  );
}

function updateLocalBackendStore(
  checkResult: LocalBackendUpdateCheck,
  generation: number,
  allowDuringAdoption = false
): void {
  if (!canCommitLocalBackendRead(generation, allowDuringAdoption)) return;

  const { error, ...status } = checkResult;
  useLocalBackendUpdateStore.setState(
    error ? { error, checking: false } : { ...status, error, checking: false }
  );
}

/** Refresh the backend status in the shared update store without any mutation. */
export async function refreshLocalBackendUpdateState(
  allowDuringAdoption = false
): Promise<LocalBackendUpdateCheck> {
  const generation = beginLocalBackendRead();
  if (canCommitLocalBackendRead(generation, allowDuringAdoption)) {
    useLocalBackendUpdateStore.setState({ checking: true });
  }
  const checkResult = await checkLocalBackendUpdate();
  updateLocalBackendStore(checkResult, generation, allowDuringAdoption);
  return checkResult;
}

/**
 * Explicitly adopt a detected legacy backend, then refresh its read-only
 * update status. This command never initializes a project or selects one.
 */
export async function adoptLocalBackend(): Promise<LocalBackendAdoptionResult | null> {
  localBackendAdoptionInFlight = true;
  beginLocalBackendRead();
  useLocalBackendUpdateStore.setState({ adoption: { status: "adopting" } });

  try {
    const result = await unwrapCommand(commands.adoptLocalBackend(true));
    if (result.status !== "ready") {
      throw new Error(
        result.adoption_message ??
          "Backend adoption still requires explicit confirmation."
      );
    }

    const refreshed = await refreshLocalBackendUpdateState(true);
    const message = refreshed.error
      ? "The existing backend was adopted successfully, but its status could not be refreshed. Use Check again to retry the read-only status check."
      : "The existing PostgreSQL 17 volume and backend account/token were preserved.";

    useLocalBackendUpdateStore.setState({
      adoption: { status: "success", message },
    });
    return result;
  } catch (reason) {
    const message = updateCheckErrorMessage(reason);
    let refreshed: LocalBackendUpdateCheck | null = null;
    try {
      refreshed = await refreshLocalBackendUpdateState(true);
    } catch {
      // The command failure is already actionable; retain it if the read-only
      // recovery check cannot be completed.
    }
    const retryable =
      refreshed === null ||
      refreshed.error !== null ||
      refreshed.management === "adoptable_legacy";
    useLocalBackendUpdateStore.setState({
      adoption: { status: "error", message, retryable },
    });
    return null;
  } finally {
    localBackendAdoptionInFlight = false;
    beginLocalBackendRead();
  }
}

function updateCheckErrorMessage(reason: unknown): string {
  const message = errorMessage(reason);
  return message && message !== "[object Object]"
    ? message
    : "Update check failed";
}

export function localBackendUpdateNotificationId(
  update: LocalBackendUpdateInfo
): string {
  return `local-backend-update-${update.channel}-${update.version}-${update.build}`;
}

/** Check now and every 15 minutes, until the returned function is called. */
export function startLocalBackendUpdateChecks(): () => void {
  let stopped = false;
  const check = async () => {
    const { update } = await refreshLocalBackendUpdateState();
    if (!update || stopped) return;
    noticeOnce(
      localBackendUpdateNotificationId(update),
      `Local backend ${update.version} is available.`,
      "info"
    );
  };

  void check();
  const interval = window.setInterval(() => void check(), CHECK_INTERVAL_MS);
  return () => {
    stopped = true;
    window.clearInterval(interval);
  };
}
