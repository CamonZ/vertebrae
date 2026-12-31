import type { Daemon, DaemonEnrollmentMetadata } from "../bindings";

export const DAEMON_STATUSES = [
  "active",
  "pending",
  "revoked",
  "removed",
] as const;

export type KnownDaemonStatus = (typeof DAEMON_STATUSES)[number];
export type DaemonStatusFilter = KnownDaemonStatus | "unknown" | "all";

export interface DaemonStatusCounts {
  all: number;
  active: number;
  pending: number;
  revoked: number;
  removed: number;
  unknown: number;
}

export interface DaemonGroup {
  status: DaemonStatusFilter;
  daemons: Daemon[];
}

const SEARCH_FIELDS = [
  "id",
  "name",
  "display_name",
  "host",
  "hostname",
  "os",
  "operating_system",
  "architecture",
  "arch",
  "harness",
  "harness_kind",
] as const;

const STATUS_ORDER: readonly DaemonStatusFilter[] = [
  "active",
  "pending",
  "unknown",
  "revoked",
  "removed",
];

function optionalSearchValue(daemon: Daemon, field: string): string | null {
  return daemonFieldValue(daemon, field);
}

export function daemonFieldValue(daemon: Daemon, field: string): string | null {
  const value = (daemon as unknown as Record<string, unknown>)[field];
  return typeof value === "string" || typeof value === "number"
    ? String(value)
    : null;
}

export function normalizedDaemonStatus(status: string): DaemonStatusFilter {
  const normalized = status.trim().toLowerCase();
  return DAEMON_STATUSES.includes(normalized as KnownDaemonStatus)
    ? (normalized as KnownDaemonStatus)
    : "unknown";
}

export function daemonStatusLabel(status: string | DaemonStatusFilter): string {
  const normalized = status === "all" ? "all" : normalizedDaemonStatus(status);
  if (normalized === "all") return "All";
  if (normalized === "unknown") return "Unknown";
  return normalized.charAt(0).toUpperCase() + normalized.slice(1);
}

export function daemonStatusIntent(
  status: string
): "success" | "warning" | "error" | "neutral" | "info" {
  switch (normalizedDaemonStatus(status)) {
    case "active":
      return "success";
    case "pending":
      return "warning";
    case "revoked":
      return "error";
    case "removed":
      return "neutral";
    case "unknown":
      return "info";
  }
  return "neutral";
}

export function daemonSearchText(daemon: Daemon): string {
  return SEARCH_FIELDS.map((field) => optionalSearchValue(daemon, field))
    .filter((value): value is string => value !== null)
    .join(" ")
    .toLocaleLowerCase();
}

export function filterDaemons(
  daemons: readonly Daemon[],
  search: string,
  status: DaemonStatusFilter
): Daemon[] {
  const normalizedSearch = search.trim().toLocaleLowerCase();
  return daemons.filter((daemon) => {
    const statusMatches =
      status === "all" || normalizedDaemonStatus(daemon.status) === status;
    const searchMatches =
      normalizedSearch.length === 0 ||
      daemonSearchText(daemon).includes(normalizedSearch);
    return statusMatches && searchMatches;
  });
}

export function countDaemonsByStatus(
  daemons: readonly Daemon[]
): DaemonStatusCounts {
  const counts: DaemonStatusCounts = {
    all: daemons.length,
    active: 0,
    pending: 0,
    revoked: 0,
    removed: 0,
    unknown: 0,
  };
  for (const daemon of daemons) {
    counts[normalizedDaemonStatus(daemon.status)] += 1;
  }
  return counts;
}

export function groupDaemonsByStatus(
  daemons: readonly Daemon[]
): DaemonGroup[] {
  return STATUS_ORDER.map((status) => ({
    status,
    daemons: daemons.filter(
      (daemon) => normalizedDaemonStatus(daemon.status) === status
    ),
  })).filter((group) => group.daemons.length > 0);
}

/**
 * True when an enrolled daemon has no unexpired active refresh credential.
 * Such a daemon cannot renew itself; the owner must rotate and re-enroll.
 */
export function daemonRequiresReenrollment(
  metadata: DaemonEnrollmentMetadata | null | undefined,
  now = Date.now()
): boolean {
  if (!metadata?.enrolled_at || metadata.status !== "active") return false;
  return !metadata.credentials.some(
    (credential) =>
      credential.credential_kind === "refresh" &&
      credential.status === "active" &&
      Date.parse(credential.expires_at) > now
  );
}

export function formatDaemonTimestamp(
  timestamp: string | null | undefined,
  fallback = "Unavailable"
): string {
  if (!timestamp) return fallback;
  const parsed = new Date(timestamp);
  if (Number.isNaN(parsed.getTime())) return "Unknown";
  return parsed.toLocaleString(undefined, {
    dateStyle: "medium",
    timeStyle: "short",
  });
}

export function formatDaemonHeartbeatAge(
  timestamp: string | null | undefined,
  now = Date.now()
): string {
  if (!timestamp) return "Unavailable";
  const parsed = Date.parse(timestamp);
  if (Number.isNaN(parsed)) return "Unknown";
  const seconds = Math.max(0, Math.floor((now - parsed) / 1000));
  if (seconds < 60) return seconds === 0 ? "Just now" : `${seconds}s ago`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  return `${Math.floor(hours / 24)}d ago`;
}

const isRecord = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/**
 * Counts the entries of every reported group, as Sacrum does when it derives
 * daemon health, so only a healthy report reads as fully ready.
 */
export function formatDaemonCapabilityReadiness(capabilities: unknown): string {
  if (!isRecord(capabilities)) return "Unknown";

  const entries = Object.values(capabilities)
    .filter(isRecord)
    .flatMap((group) => Object.values(group));
  const ready = entries.filter((entry) => entry === true).length;
  const unavailable = entries.filter((entry) => entry === false).length;
  const unknown = entries.length - ready - unavailable;
  if (unknown === entries.length) return "Unknown";

  const shortfalls = [
    unavailable > 0 && `${unavailable} unavailable`,
    unknown > 0 && `${unknown} unknown`,
  ].filter(Boolean);
  const summary = `${ready}/${entries.length} ready`;
  return shortfalls.length === 0
    ? summary
    : `${summary} (${shortfalls.join(", ")})`;
}
