import type { AssetInstall, LocalBackendRuntimes } from "../bindings";
import {
  agentHarnesses,
  daemonBlocker,
  daemonName,
  isBackendConfigured,
  isToolAvailable,
  registrationWith,
  REQUIRED_TOOLS,
  type MachineSnapshot,
  type Probe,
  type Registration,
  type RowKey,
} from "./machineChecklist";

export const ROW_TITLES: Record<RowKey, string> = {
  tools: "Tools",
  agents: "Agents",
  backend: "Backend",
  daemon: "Daemon",
  assets: "Skills and agent context",
};

export const TOOL_NAMES = { cli: "vtb", daemon: "vtb-daemon", gate: "vtb-gate", scorer: "vtb-scorer" } as const;

export const runtimeLabel = (runtime: string) => (runtime === "podman" ? "Podman" : "Docker");

export const parentDirectory = (path: string) => path.replace(/\/[^/]+$/, "").replace(/^\/(Users|home)\/[^/]+/, "~");

export function listNames(names: readonly string[]) {
  if (names.length <= 1) return names.join("");

  return `${names.slice(0, -1).join(", ")} and ${names.at(-1) ?? ""}`;
}

function toolsSummary(snapshot: MachineSnapshot) {
  if (snapshot.tools.status !== "ok") return null;

  const status = snapshot.tools.data;
  const missing = REQUIRED_TOOLS.filter((key) => !isToolAvailable(status[key])).map((key) => TOOL_NAMES[key]);

  if (missing.length > 0) return `${listNames(missing)} ${missing.length === 1 ? "is" : "are"} not installed`;

  const managed = REQUIRED_TOOLS.every((key) => status[key].installed_at_symlink);
  const location = managed ? `in ${parentDirectory(status.cli.symlink_path)}` : "on your PATH";
  return isToolAvailable(status.scorer) ? `All four tools ${location}` : `vtb, vtb-daemon and vtb-gate ${location}`;
}

function agentsSummary(snapshot: MachineSnapshot) {
  if (snapshot.agents.status !== "ok") return null;

  const harnesses = agentHarnesses(snapshot.agents.data);
  const found = harnesses.filter((info) => info.available).map((info) => info.label);
  const missing = harnesses.filter((info) => !info.available).map((info) => info.label);

  if (found.length === 0) return `${listNames(missing)} not found`;
  if (missing.length === 0) return `${listNames(found)} found`;

  return `${listNames(found)} found · ${listNames(missing)} not found`;
}

function backendSummary(snapshot: MachineSnapshot, runtimes: Probe<LocalBackendRuntimes>) {
  if (snapshot.backend.status !== "ok") return null;

  const status = snapshot.backend.data;
  if (!isBackendConfigured(status)) return "Not connected";

  const savedRuntime = runtimes.status === "ok" ? runtimes.data.saved_runtime : null;
  return savedRuntime ? `Local, on ${runtimeLabel(savedRuntime)} · ${status.url}` : `Existing backend · ${status.url}`;
}

const REGISTRATION_ISSUES: Record<Exclude<Registration, "not_enrolled" | "verified" | "unlinked">, string> = {
  unverified: "Could not confirm this registration",
  retired: "Registration removed",
  legacy: "Registration out of date",
  other_backend: "Registered with another backend",
  other_account: "Registered with another account",
  other_location: "Registration belongs to another computer",
};

const SERVICE_SUMMARIES = { running: "running", loaded: "stopped", not_loaded: "not started at login", worktree_stopped: "worktree daemon stopped" } as const;

const BLOCKER_SUMMARIES = { tool: "Waits for vtb-daemon", backend: "Waits for the backend" } as const;

function daemonSummary(snapshot: MachineSnapshot) {
  const { backend, daemon, tools } = snapshot;
  if (daemon.status !== "ok" || backend.status !== "ok") return null;

  const name = daemonName(daemon.data);
  const registration = registrationWith(daemon.data, backend.data.url);
  if (registration === "not_enrolled") return `Registers as ${name}`;
  if (registration !== "verified" && registration !== "unlinked") return REGISTRATION_ISSUES[registration];

  return tools.status === "ok" ? `${name} · ${SERVICE_SUMMARIES[tools.data.service.kind]}` : name;
}

function assetCount(asset: AssetInstall, noun: string) {
  return asset.state === "installed" ? `${String(asset.files)} ${noun}` : `${noun} failed`;
}

function assetsSummary(snapshot: MachineSnapshot) {
  if (snapshot.assets.status !== "ok") return null;

  const { skills, agent_context } = snapshot.assets.data;
  return `${assetCount(skills, "skill files")} · ${assetCount(agent_context, "agent-context docs")}`;
}

export function rowSummary(snapshot: MachineSnapshot, row: RowKey, runtimes: Probe<LocalBackendRuntimes>) {
  const blocker = row === "daemon" ? daemonBlocker(snapshot) : null;
  if (blocker) return BLOCKER_SUMMARIES[blocker];

  const probe = snapshot[row];
  if (probe.status === "error") return probe.message;

  switch (row) {
    case "tools": return toolsSummary(snapshot);
    case "agents": return agentsSummary(snapshot);
    case "backend": return backendSummary(snapshot, runtimes);
    case "daemon": return daemonSummary(snapshot);
    case "assets": return assetsSummary(snapshot);
  }
}
