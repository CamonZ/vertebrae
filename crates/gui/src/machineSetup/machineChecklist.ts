import type {
  AssetInstall,
  ComponentStatus,
  DaemonEnrollment,
  EnrollmentCheck,
  InstallationStatus,
  InstallSelection,
  LocalChatHarnessCatalog,
  LocalChatHarnessInfo,
  LocalDaemonStatus,
  MachineAssets,
  SacrumConfigStatus,
} from "../bindings";

export type Probe<T> =
  | { status: "pending" }
  | { status: "error"; message: string }
  | { status: "ok"; data: T };

export interface MachineSnapshot {
  tools: Probe<InstallationStatus>;
  agents: Probe<LocalChatHarnessCatalog>;
  backend: Probe<SacrumConfigStatus>;
  daemon: Probe<LocalDaemonStatus>;
  assets: Probe<MachineAssets>;
}

export type ReadinessProbes = Pick<MachineSnapshot, "tools" | "backend" | "daemon">;
export type DaemonBlocker = "tool" | "backend";

export type RowKey = keyof MachineSnapshot;
export type RowState = "checking" | "waiting" | "missing" | "working" | "ready" | "error";
export type MachineReadiness = "checking" | "needs_setup" | "ready";
export type ToolKey = keyof InstallSelection;

export const ROW_ORDER: readonly RowKey[] = ["backend", "tools", "daemon", "agents", "assets"];
const FOCUS_ORDER: readonly RowKey[] = ["backend", "tools", "daemon", "agents"];
export const REQUIRED_TOOLS: readonly ToolKey[] = ["cli", "daemon", "gate"];
export const TOOL_ORDER: readonly ToolKey[] = [...REQUIRED_TOOLS, "scorer"];
const AGENT_HARNESSES = ["claude", "codex"] as const;

/** Another version counts. Installing over it by itself would interrupt its daemon. */
export const isToolAvailable = (component: ComponentStatus) =>
  component.installed_at_symlink || component.on_path;

const hasAllRequiredBinaries = (status: InstallationStatus) =>
  REQUIRED_TOOLS.every((key) => isToolAvailable(status[key]));

export const isBackendConfigured = (status: SacrumConfigStatus) =>
  status.config_exists && status.has_token && status.url.trim() !== "";

const withoutTrailingSlash = (url: string) => url.trim().replace(/\/+$/, "");

export const daemonName = ({ check, computer_name }: LocalDaemonStatus) =>
  "registered_name" in check ? check.registered_name : computer_name;

export type Registration =
  | Exclude<DaemonEnrollment["state"], "enrolled">
  | "other_backend"
  | EnrollmentCheck["result"];

export function registrationWith({ enrollment, check }: LocalDaemonStatus, backendUrl: string): Registration {
  if (enrollment.state !== "enrolled") return enrollment.state;
  if (withoutTrailingSlash(enrollment.endpoint) !== withoutTrailingSlash(backendUrl)) return "other_backend";

  return check.result;
}

const REGISTRATION_STATES: Record<Registration, "ready" | "error" | "missing"> = {
  verified: "ready",
  unlinked: "ready",
  unverified: "error",
  not_enrolled: "missing",
  retired: "missing",
  legacy: "missing",
  other_backend: "missing",
  other_account: "missing",
  other_location: "missing",
};

const needsRegistration = (daemon: LocalDaemonStatus, backendUrl: string) =>
  REGISTRATION_STATES[registrationWith(daemon, backendUrl)] === "missing";

export function daemonBlocker({ tools, backend }: Pick<MachineSnapshot, "tools" | "backend">): DaemonBlocker | null {
  if (tools.status === "ok" && !isToolAvailable(tools.data.daemon)) return "tool";
  if (backend.status === "error") return "backend";
  if (backend.status === "ok" && !isBackendConfigured(backend.data)) return "backend";

  return null;
}

export const canProbeDaemon = (probes: Pick<MachineSnapshot, "tools" | "backend">) =>
  probes.tools.status !== "pending" && probes.backend.status === "ok" && daemonBlocker(probes) === null;

export function agentHarnesses(catalog: LocalChatHarnessCatalog): LocalChatHarnessInfo[] {
  return AGENT_HARNESSES.flatMap((kind) => catalog.harnesses.filter((info) => info.harness === kind));
}

const isAssetInstalled = (asset: AssetInstall) => asset.state === "installed";

function probeState<T>(probe: Probe<T>, isReady: (data: T) => boolean): RowState {
  switch (probe.status) {
    case "pending": return "checking";
    case "error": return "error";
    case "ok": return isReady(probe.data) ? "ready" : "missing";
  }
}

const toolsState = (probe: Probe<InstallationStatus>) => probeState(probe, hasAllRequiredBinaries);
const backendState = (probe: Probe<SacrumConfigStatus>) => probeState(probe, isBackendConfigured);

function daemonState({ tools, backend, daemon }: ReadinessProbes): RowState {
  if (daemonBlocker({ tools, backend })) return "waiting";
  if (backend.status !== "ok") return "checking";

  if (daemon.status !== "ok") return probeState(daemon, () => true);

  return REGISTRATION_STATES[registrationWith(daemon.data, backend.data.url)];
}

function agentsState(probe: Probe<LocalChatHarnessCatalog>): RowState {
  return probeState(probe, (catalog) => agentHarnesses(catalog).some((info) => info.available));
}

function assetsState(probe: Probe<MachineAssets>): RowState {
  if (probe.status !== "ok") return probeState(probe, () => true);

  const installed = [probe.data.skills, probe.data.agent_context].every(isAssetInstalled);
  return installed ? "ready" : "error";
}

export function rowState(snapshot: MachineSnapshot, row: RowKey): RowState {
  switch (row) {
    case "tools": return toolsState(snapshot.tools);
    case "agents": return agentsState(snapshot.agents);
    case "backend": return backendState(snapshot.backend);
    case "daemon": return daemonState(snapshot);
    case "assets": return assetsState(snapshot.assets);
  }
}

export const missingTools = (status: InstallationStatus): ToolKey[] =>
  TOOL_ORDER.filter((key) => !isToolAvailable(status[key]));

export function registrationTarget(snapshot: ReadinessProbes): string | null {
  const { backend, daemon } = snapshot;
  if (daemonBlocker(snapshot) || backend.status !== "ok" || daemon.status !== "ok") return null;

  return needsRegistration(daemon.data, backend.data.url) ? backend.data.url : null;
}

export function serviceTarget({ tools, backend, daemon }: ReadinessProbes): string | null {
  if (daemonBlocker({ tools, backend })) return null;
  if (tools.status !== "ok" || backend.status !== "ok" || daemon.status !== "ok") return null;
  const { kind } = tools.data.service;
  if (kind !== "not_loaded" && kind !== "worktree_stopped") return null;
  if (needsRegistration(daemon.data, backend.data.url)) return null;

  return daemon.data.enrollment.state === "enrolled" ? daemon.data.enrollment.daemon_id : null;
}

export const focusRow = (snapshot: MachineSnapshot): RowKey | null =>
  FOCUS_ORDER.find((row) => rowState(snapshot, row) === "missing") ?? null;

const isSatisfied = (state: RowState) => state === "ready" || state === "error";

export function machineReadiness(probes: ReadinessProbes): MachineReadiness {
  const toolsRow = toolsState(probes.tools);
  const backendRow = backendState(probes.backend);

  if (toolsRow === "checking" || backendRow === "checking") return "checking";
  if (!isSatisfied(toolsRow) || backendRow !== "ready") return "needs_setup";

  const daemonRow = daemonState(probes);
  if (daemonRow === "checking") return "checking";

  return isSatisfied(daemonRow) ? "ready" : "needs_setup";
}
