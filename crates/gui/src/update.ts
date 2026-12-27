import { check } from "@tauri-apps/plugin-updater";
import { invoke } from "@tauri-apps/api/core";
import {
  commands,
  type LocalBackendAdoptionResult,
  type LocalBackendUpdateStatus,
} from "./bindings";
import { flushChatWorkspacePersistence } from "./chat/chatWorkspacePersistence";
import { errorMessage, unwrapCommand } from "./query/commandResult";
import { useNotificationStore } from "./stores/notificationStore";
import {
  GUI_UPDATE_CHANNELS,
  GUI_UPDATE_CHANNEL,
  useGuiUpdateStore,
  type GuiUpdateChannel,
  type GuiUpdateChannelState,
  type GuiUpdateInfo,
  type GuiUpdateTransactionResult,
  type BackendManagement,
  type LocalBackendUpdateInfo,
  type LocalBackendUpdateDiagnostic,
  type LocalBackendUpdateResult,
} from "./stores/guiUpdateStore";

export { GUI_UPDATE_CHANNEL } from "./stores/guiUpdateStore";
export type { GuiUpdateInfo } from "./stores/guiUpdateStore";
export type { GuiUpdateTransactionResult } from "./stores/guiUpdateStore";
export type {
  LocalBackendUpdateDiagnostic,
  LocalBackendUpdateInfo,
  LocalBackendUpdateResult,
} from "./stores/guiUpdateStore";

export const GUI_UPDATE_INTERVAL_MS = 15 * 60 * 1000;

function applyStateForResult(result: GuiUpdateTransactionResult) {
  if (result.state === "retryable_failure") return "retryable_failure" as const;
  if (result.state === "partial_failure") return "partial_failure" as const;
  return "success" as const;
}

export async function applyApprovedGuiUpdate(
  update: GuiUpdateInfo
): Promise<GuiUpdateTransactionResult | null> {
  if (useGuiUpdateStore.getState().apply.status === "applying") {
    return null;
  }

  useGuiUpdateStore.setState((state) => ({
    ...state,
    apply: { status: "applying", result: null },
  }));

  try {
    // Flush pending chat workspace layout and drafts while the current daemon
    // is still running, before apply_approved_component_update restarts it.
    await flushChatWorkspacePersistence();
    const result = await invoke<GuiUpdateTransactionResult>(
      "apply_approved_component_update",
      {
        approved: true,
        channel: update.channel ?? GUI_UPDATE_CHANNEL,
        version: update.version,
        build: update.build ?? null,
      }
    );
    const status = applyStateForResult(result);
    if (
      status === "success" &&
      result.state === "deferred_relaunch" &&
      result.transaction_id
    ) {
      await flushChatWorkspacePersistence();
      try {
        await invoke("relaunch_for_update", {
          transactionId: result.transaction_id,
        });
      } catch (relaunchReason) {
        const message = updateCheckErrorMessage(relaunchReason);
        const recoveryResult: GuiUpdateTransactionResult = {
          ...result,
          recovery_action: `The update installed, but automatic restart did not complete (${message}). Restart Vertebrae manually to open the installed version.`,
        };
        useGuiUpdateStore.setState((state) => ({
          ...state,
          apply: { status: "success", result: recoveryResult },
        }));
        return recoveryResult;
      }
    }
    useGuiUpdateStore.setState((state) => ({
      ...state,
      apply: { status, result },
    }));
    return result;
  } catch (reason) {
    const message = updateCheckErrorMessage(reason);
    useGuiUpdateStore.setState((state) => ({
      ...state,
      apply: { status: "error", message },
    }));
    return null;
  }
}

export async function applyApprovedLocalBackendUpdate(
  update: LocalBackendUpdateInfo
): Promise<LocalBackendUpdateResult | null> {
  useGuiUpdateStore.setState((state) => ({
    ...state,
    localBackend: {
      ...state.localBackend,
      apply: { status: "applying" },
    },
  }));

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
    useGuiUpdateStore.setState((state) => ({
      ...state,
      localBackend: {
        ...state.localBackend,
        update: null,
        currentVersion: result.version,
        currentBuild: result.build,
        currentImageRef: result.image_ref ?? result.imageRef,
        currentImageCreatedAt:
          result.generated_at ?? result.generatedAt ?? null,
        apply: { status: "success", result },
      },
    }));
    return result;
  } catch (reason) {
    const message = updateCheckErrorMessage(reason);
    useGuiUpdateStore.setState((state) => ({
      ...state,
      localBackend: {
        ...state.localBackend,
        apply: { status: "error", message },
      },
    }));
    return null;
  }
}

export async function relaunchGuiApplication(): Promise<void> {
  await flushChatWorkspacePersistence();
  await invoke("relaunch_application");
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

const notifiedUpdateRecoveryIds = new Set<string>();

export function resetUpdateRecoveryNotificationDeduplication(): void {
  notifiedUpdateRecoveryIds.clear();
}

/**
 * Reconcile the durable update journal on startup without triggering any
 * automatic relaunch. Surfaces actionable recovery steps via notifications
 * when a previous update was interrupted or failed verification.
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

    const entityId = `update-recovery-${notice.transaction_id}`;
    const { notifications, addNotification } = useNotificationStore.getState();
    if (
      !notifiedUpdateRecoveryIds.has(entityId) &&
      !notifications.some(
        (notification) =>
          notification.entity === "application" &&
          notification.entityId === entityId
      )
    ) {
      const steps =
        notice.recovery_steps.length > 0
          ? ` ${notice.recovery_steps.join(" ")}`
          : "";
      addNotification({
        message: `${notice.message}${steps}`,
        type: "warning",
        entity: "application",
        entityId,
      });
      notifiedUpdateRecoveryIds.add(entityId);
    }
    return notice;
  } catch {
    return null;
  }
}

/**
 * Check the signed GUI update manifest without downloading, installing, or
 * relaunching the application. Installation remains an explicit user action.
 */
async function readGuiUpdate(): Promise<GuiUpdateInfo | null> {
  const update = await check();
  if (!update) return null;

  // Tauri exposes `body` and `date` from the updater manifest. Keep the
  // adapter tolerant of the optional release metadata added to newer
  // manifests while preserving the small legacy result used by the checker
  // tests and existing callers.
  const metadata = update as unknown as {
    body?: unknown;
    build?: unknown;
    channel?: unknown;
    components?: GuiUpdateInfo["components"];
    date?: unknown;
    notes?: unknown;
    preflight?: GuiUpdateInfo["verification"];
    pub_date?: unknown;
    releaseNotes?: unknown;
    verification?: GuiUpdateInfo["verification"];
  };
  const releaseNotes = [
    metadata.releaseNotes,
    metadata.body,
    metadata.notes,
  ].find(
    (value): value is string => typeof value === "string" && value.length > 0
  );
  const publicationDate = [metadata.date, metadata.pub_date].find(
    (value): value is string => typeof value === "string" && value.length > 0
  );
  const build =
    typeof metadata.build === "string" && metadata.build.length > 0
      ? metadata.build
      : undefined;
  const channel =
    typeof metadata.channel === "string" && metadata.channel.length > 0
      ? metadata.channel
      : GUI_UPDATE_CHANNEL;

  return {
    channel,
    currentVersion: update.currentVersion,
    version: update.version,
    ...(build ? { build } : {}),
    ...(publicationDate
      ? { date: publicationDate, publishedAt: publicationDate }
      : {}),
    ...(releaseNotes ? { releaseNotes } : {}),
    ...(metadata.components ? { components: metadata.components } : {}),
    ...(metadata.verification
      ? { verification: metadata.verification }
      : metadata.preflight
        ? { verification: metadata.preflight }
        : {}),
  };
}

export interface GuiUpdateChannelCheck extends GuiUpdateChannelState {
  channel: GuiUpdateChannel;
  endpoint: string;
}

interface NativeGuiUpdateChannelStatus {
  channel: GuiUpdateChannel;
  endpoint: string;
  available: boolean;
  release: {
    currentVersion: string;
    version: string;
    date: string | null;
    body: string | null;
    rawJson: Record<string, unknown>;
    isUpdate: boolean;
  } | null;
  error: string | null;
}

export interface LocalBackendUpdateCheck {
  management: BackendManagement;
  configured: boolean;
  channel: GuiUpdateChannel | null;
  currentVersion: string | null;
  currentBuild: string | null;
  currentImageRef: string | null;
  currentImageCreatedAt: string | null;
  update: LocalBackendUpdateInfo | null;
  adoptionMessage: string | null;
  diagnostic: LocalBackendUpdateDiagnostic | null;
  error: string | null;
}

function backendManagement(
  status: LocalBackendUpdateStatus
): BackendManagement {
  if (
    status.management === "managed_local" ||
    status.management === "adoptable_legacy" ||
    status.management === "adoption_recovery_required" ||
    status.management === "external" ||
    status.management === "not_configured"
  ) {
    return status.management;
  }
  return status.management === undefined && status.configured
    ? "managed_local"
    : "not_configured";
}

function backendUpdateChannel(
  channel: string | null | undefined
): GuiUpdateChannel | null {
  return channel === "master" || channel === "release" ? channel : null;
}

function updateFromChannelRelease(
  status: NativeGuiUpdateChannelStatus
): GuiUpdateInfo | null {
  const release = status.release;
  if (!status.available || !release || !release.isUpdate) return null;

  const metadata = release.rawJson;
  const releaseNotes = [
    metadata.releaseNotes,
    metadata.body,
    metadata.notes,
    release.body,
  ].find(
    (value): value is string => typeof value === "string" && value.length > 0
  );
  const publicationDate = [
    metadata.date,
    metadata.pub_date,
    metadata.pubDate,
    release.date,
  ].find(
    (value): value is string => typeof value === "string" && value.length > 0
  );

  return {
    channel: status.channel,
    currentVersion: release.currentVersion,
    version: release.version,
    ...(typeof metadata.build === "string" && metadata.build.length > 0
      ? { build: metadata.build }
      : {}),
    ...(publicationDate
      ? { date: publicationDate, publishedAt: publicationDate }
      : {}),
    ...(releaseNotes ? { releaseNotes } : {}),
    ...(metadata.components ? { components: metadata.components } : {}),
    ...(metadata.verification
      ? { verification: metadata.verification }
      : metadata.preflight
        ? { verification: metadata.preflight }
        : {}),
  };
}

/** Check both signed release channels without downloading or installing. */
export async function checkGuiUpdateChannels(): Promise<
  GuiUpdateChannelCheck[]
> {
  const statuses = await invoke<NativeGuiUpdateChannelStatus[]>(
    "check_gui_update_channels"
  );

  return statuses.map((status) => ({
    channel: status.channel,
    endpoint: status.endpoint,
    available: status.available,
    currentVersion: status.release?.currentVersion ?? null,
    latestVersion: status.release?.version ?? null,
    update: updateFromChannelRelease(status),
    error: status.error,
  }));
}

export async function checkLocalBackendUpdate(): Promise<LocalBackendUpdateCheck> {
  try {
    const status = await unwrapCommand(commands.checkLocalBackendUpdate());
    const latest = status.latest;
    const management = backendManagement(status);
    const channel = backendUpdateChannel(status.channel);
    return {
      management,
      configured: status.configured,
      channel,
      currentVersion: status.current_version ?? null,
      currentBuild: status.current_build ?? null,
      currentImageRef: status.current_image_ref,
      currentImageCreatedAt: status.current_generated_at ?? null,
      adoptionMessage: status.adoption_message ?? null,
      diagnostic: status.diagnostic ?? null,
      update:
        status.available && latest && channel
          ? {
              channel,
              currentImageRef: status.current_image_ref ?? "unknown",
              currentImageCreatedAt: status.current_generated_at ?? null,
              version: latest.version,
              build: latest.build,
              imageRef: latest.image_ref,
              generatedAt: latest.generated_at ?? null,
            }
          : null,
      error: null,
    };
  } catch (reason) {
    return {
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
      error: updateCheckErrorMessage(reason),
    };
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

  useGuiUpdateStore.setState((state) => ({
    ...state,
    localBackend: checkResult.error
      ? {
          ...state.localBackend,
          error: checkResult.error,
          checking: false,
        }
      : {
          ...state.localBackend,
          management: checkResult.management,
          configured: checkResult.configured,
          channel: checkResult.channel,
          currentVersion: checkResult.currentVersion,
          currentBuild: checkResult.currentBuild,
          currentImageRef: checkResult.currentImageRef,
          currentImageCreatedAt: checkResult.currentImageCreatedAt,
          update: checkResult.update,
          adoptionMessage: checkResult.adoptionMessage,
          diagnostic: checkResult.diagnostic,
          error: null,
          checking: false,
        },
  }));
}

/** Refresh the backend status in the shared update store without any mutation. */
export async function refreshLocalBackendUpdateState(
  allowDuringAdoption = false
): Promise<LocalBackendUpdateCheck> {
  const generation = beginLocalBackendRead();
  if (canCommitLocalBackendRead(generation, allowDuringAdoption)) {
    useGuiUpdateStore.setState((state) => ({
      ...state,
      localBackend: { ...state.localBackend, checking: true },
    }));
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
  useGuiUpdateStore.setState((state) => ({
    ...state,
    localBackend: {
      ...state.localBackend,
      adoption: { status: "adopting" },
    },
  }));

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

    useGuiUpdateStore.setState((state) => ({
      ...state,
      localBackend: {
        ...state.localBackend,
        adoption: {
          status: "success",
          message,
        },
      },
    }));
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
    useGuiUpdateStore.setState((state) => ({
      ...state,
      localBackend: {
        ...state.localBackend,
        adoption: { status: "error", message, retryable },
      },
    }));
    return null;
  } finally {
    localBackendAdoptionInFlight = false;
    beginLocalBackendRead();
  }
}

/**
 * Safe one-shot wrapper retained for callers that only need the optional
 * result. The lifecycle scheduler uses the rejecting reader so it can expose
 * transient errors without turning them into a false "current" state.
 */
export async function checkGuiUpdate(): Promise<GuiUpdateInfo | null> {
  try {
    return await readGuiUpdate();
  } catch {
    return null;
  }
}

export interface GuiUpdateSchedulerTimers {
  setInterval: (callback: () => void, delay: number) => unknown;
  clearInterval: (id: unknown) => void;
}

export interface GuiUpdateSchedulerOptions {
  check?: () => Promise<GuiUpdateInfo | null>;
  checkChannels?: () => Promise<GuiUpdateChannelCheck[]>;
  checkLocalBackend?: () => Promise<LocalBackendUpdateCheck>;
  intervalMs?: number;
  timers?: GuiUpdateSchedulerTimers;
  reportFailure?: (message: string) => Promise<unknown>;
}

export interface GuiUpdateScheduler {
  start: () => void;
  stop: () => void;
}

const notifiedGuiUpdateIds = new Set<string>();
const notifiedLocalBackendUpdateIds = new Set<string>();

function updateCheckErrorMessage(reason: unknown): string {
  const message = errorMessage(reason);
  return message && message !== "[object Object]"
    ? message
    : "Update check failed";
}

const browserTimers: GuiUpdateSchedulerTimers = {
  setInterval: (callback, delay) => window.setInterval(callback, delay),
  clearInterval: (id) => window.clearInterval(id as number),
};

/**
 * Own the immediate check and polling interval for the GUI lifecycle.
 *
 * The scheduler is intentionally independent from React state. This keeps the
 * timer and its single-flight guard testable while allowing the App component
 * to dispose both the timer and stale promise callbacks on unmount.
 */
export function createGuiUpdateScheduler(
  options: GuiUpdateSchedulerOptions = {}
): GuiUpdateScheduler {
  const checkUpdate = options.check ?? readGuiUpdate;
  const checkChannels = options.checkChannels;
  const checkLocalBackend = options.checkLocalBackend;
  const intervalMs = options.intervalMs ?? GUI_UPDATE_INTERVAL_MS;
  const timers = options.timers ?? browserTimers;
  const reportFailure =
    options.reportFailure ??
    ((message: string) =>
      invoke("diagnose_gui_update_check", { reason: message }));

  let started = false;
  let lifecycleGeneration = 0;
  let intervalId: unknown;
  let inFlight = false;
  let requestId = 0;
  let runAfterRestart = false;

  function isCurrentLifecycle(generation: number): boolean {
    return started && lifecycleGeneration === generation;
  }

  async function runCheck(generation: number): Promise<void> {
    if (!isCurrentLifecycle(generation) || inFlight) return;

    inFlight = true;
    const currentRequestId = ++requestId;
    useGuiUpdateStore.setState((state) => ({
      ...state,
      checking: true,
      error: null,
      status: "checking",
    }));

    try {
      if (checkChannels) {
        const channelChecks = await checkChannels();
        const localBackendGeneration = checkLocalBackend
          ? beginLocalBackendRead()
          : null;
        if (
          localBackendGeneration !== null &&
          canCommitLocalBackendRead(localBackendGeneration)
        ) {
          useGuiUpdateStore.setState((state) => ({
            ...state,
            localBackend: { ...state.localBackend, checking: true },
          }));
        }
        const localBackendCheck = checkLocalBackend
          ? await checkLocalBackend()
          : null;
        if (!isCurrentLifecycle(generation)) return;

        const currentState = useGuiUpdateStore.getState();
        const checkedChannels = GUI_UPDATE_CHANNELS.reduce(
          (channels, channel) => {
            const checked = channelChecks.find(
              (result) => result.channel === channel
            );
            channels[channel] = checked ?? {
              available: false,
              currentVersion: null,
              latestVersion: null,
              update: null,
              error: "No signed channel result was returned.",
            };
            return channels;
          },
          {} as typeof currentState.channels
        );
        const selectedChannel = checkedChannels[currentState.selectedChannel]
          ?.available
          ? currentState.selectedChannel
          : (GUI_UPDATE_CHANNELS.find(
              (channel) => checkedChannels[channel].available
            ) ?? currentState.selectedChannel);
        const selected = checkedChannels[selectedChannel];
        const status = selected.available
          ? selected.update
            ? "available"
            : "current"
          : "unavailable";

        useGuiUpdateStore.setState((state) => ({
          ...state,
          available: selected.update,
          channels: checkedChannels,
          checking: false,
          currentVersion: selected.currentVersion,
          error: selected.error,
          selectedChannel,
          status,
          localBackend:
            localBackendCheck &&
            localBackendGeneration !== null &&
            canCommitLocalBackendRead(localBackendGeneration)
            ? {
                ...state.localBackend,
                management: localBackendCheck.error
                  ? state.localBackend.management
                  : localBackendCheck.management,
                configured: localBackendCheck.error
                  ? state.localBackend.configured
                  : localBackendCheck.configured,
                channel: localBackendCheck.error
                  ? state.localBackend.channel
                  : localBackendCheck.channel,
                currentVersion: localBackendCheck.error
                  ? state.localBackend.currentVersion
                  : localBackendCheck.currentVersion,
                currentBuild: localBackendCheck.error
                  ? state.localBackend.currentBuild
                  : localBackendCheck.currentBuild,
                currentImageRef: localBackendCheck.error
                  ? state.localBackend.currentImageRef
                  : localBackendCheck.currentImageRef,
                currentImageCreatedAt: localBackendCheck.error
                  ? state.localBackend.currentImageCreatedAt
                  : localBackendCheck.currentImageCreatedAt,
                update: localBackendCheck.error
                  ? state.localBackend.update
                  : localBackendCheck.update,
                adoptionMessage: localBackendCheck.error
                  ? state.localBackend.adoptionMessage
                  : localBackendCheck.adoptionMessage,
                diagnostic: localBackendCheck.error
                  ? state.localBackend.diagnostic
                  : localBackendCheck.diagnostic,
                error: localBackendCheck.error,
                checking: false,
              }
            : state.localBackend,
        }));
        if (selected.update) notifyGuiUpdateAvailable(selected.update);
        if (localBackendCheck?.update) {
          notifyLocalBackendUpdateAvailable(localBackendCheck.update);
        }
        return;
      }

      const update = await checkUpdate();
      if (!isCurrentLifecycle(generation)) return;

      if (update) {
        useGuiUpdateStore.setState((state) => ({
          ...state,
          available: update,
          checking: false,
          currentVersion: update.currentVersion,
          error: null,
          status: "available",
        }));
        notifyGuiUpdateAvailable(update);
      } else {
        useGuiUpdateStore.setState((state) => ({
          ...state,
          available: null,
          checking: false,
          error: null,
          status: "current",
        }));
      }
    } catch (reason) {
      if (!isCurrentLifecycle(generation)) return;

      const message = updateCheckErrorMessage(reason);
      console.warn("[GUI updater] Signed update check failed", {
        message,
        reason,
        retryInMs: intervalMs,
      });
      void Promise.resolve()
        .then(() => reportFailure(message))
        .catch(() => undefined);

      useGuiUpdateStore.setState((state) => ({
        ...state,
        checking: false,
        // Keep `available` and `currentVersion`: a network failure is not
        // evidence that the previously observed release disappeared.
        error: message,
        status: "error",
      }));
    } finally {
      if (requestId === currentRequestId) {
        inFlight = false;
      }

      if (started && runAfterRestart && !inFlight) {
        runAfterRestart = false;
        void runCheck(lifecycleGeneration);
      }
    }
  }

  return {
    start() {
      if (started) return;

      started = true;
      lifecycleGeneration += 1;
      const generation = lifecycleGeneration;
      if (inFlight) {
        // React StrictMode can replay an effect while the first request is
        // still pending. Wait for that request to settle before retrying so
        // the replay cannot create overlapping network calls.
        runAfterRestart = true;
      } else {
        void runCheck(generation);
      }
      intervalId = timers.setInterval(() => {
        void runCheck(lifecycleGeneration);
      }, intervalMs);
    },

    stop() {
      if (!started) return;

      started = false;
      lifecycleGeneration += 1;
      runAfterRestart = false;
      if (intervalId !== undefined) {
        timers.clearInterval(intervalId);
        intervalId = undefined;
      }
      // The updater promise cannot be cancelled by tauri-plugin-updater. Its
      // callbacks remain harmless because they fail the lifecycle-generation
      // check above, and `inFlight` stays true until the promise settles.
    },
  };
}

/** Add one session notification for a newly discovered channel/release. */
export function notifyGuiUpdateAvailable(update: GuiUpdateInfo): void {
  const entityId = guiUpdateNotificationId(update);
  const { notifications, addNotification } = useNotificationStore.getState();
  if (notifiedGuiUpdateIds.has(entityId)) return;
  if (
    notifications.some(
      (notification) =>
        notification.entity === "application" &&
        notification.entityId === entityId
    )
  ) {
    return;
  }

  addNotification({
    message: `Vertebrae ${update.version} is available.`,
    type: "info",
    entity: "application",
    entityId,
  });
  notifiedGuiUpdateIds.add(entityId);
}

export function guiUpdateNotificationId(update: GuiUpdateInfo): string {
  return `gui-update-${update.channel ?? GUI_UPDATE_CHANNEL}-${update.version}`;
}

export function localBackendUpdateNotificationId(
  update: LocalBackendUpdateInfo
): string {
  return `local-backend-update-${update.channel}-${update.version}-${update.build}`;
}

export function notifyLocalBackendUpdateAvailable(
  update: LocalBackendUpdateInfo
): void {
  const entityId = localBackendUpdateNotificationId(update);
  const { notifications, addNotification } = useNotificationStore.getState();
  if (notifiedLocalBackendUpdateIds.has(entityId)) return;
  if (
    notifications.some(
      (notification) =>
        notification.entity === "application" &&
        notification.entityId === entityId
    )
  ) {
    return;
  }

  addNotification({
    message: `Local backend ${update.version} is available.`,
    type: "info",
    entity: "application",
    entityId,
  });
  notifiedLocalBackendUpdateIds.add(entityId);
}

/** Reset session deduplication between isolated consumers/tests. */
export function resetGuiUpdateNotificationDeduplication(): void {
  notifiedGuiUpdateIds.clear();
  notifiedLocalBackendUpdateIds.clear();
}
