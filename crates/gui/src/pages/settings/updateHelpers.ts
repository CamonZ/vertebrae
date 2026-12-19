import type {
  GuiUpdateChannel,
  GuiUpdateComponentInfo,
  GuiUpdateComponentKey,
  GuiUpdateInfo,
  GuiUpdateState,
} from "../../stores/guiUpdateStore";

export const UPDATE_COMPONENTS: ReadonlyArray<{ key: GuiUpdateComponentKey; label: string; aliases: string[] }> = [
  { key: "gui", label: "Vertebrae GUI", aliases: ["gui", "vertebrae gui"] },
  { key: "cli", label: "vtb CLI", aliases: ["cli", "vtb", "vtb cli"] },
  { key: "daemon", label: "vtb-daemon", aliases: ["daemon", "vtb-daemon"] },
  { key: "gate", label: "vtb-gate", aliases: ["gate", "vtb-gate"] },
  { key: "scorer", label: "vtb-scorer", aliases: ["scorer", "vtb-scorer"] },
];

export const NOT_PROVIDED = "Not provided";

export function releaseNotes(update: GuiUpdateInfo): string | null {
  const notes = update.releaseNotes ?? update.notes;
  return notes && notes.trim().length > 0 ? notes : null;
}

export const publicationDate = (u: GuiUpdateInfo): string | null => u.date ?? u.publishedAt ?? u.published_at ?? null;

function componentInfo(update: GuiUpdateInfo, key: GuiUpdateComponentKey, aliases: string[]): GuiUpdateComponentInfo | undefined {
  const components = update.components;
  if (!components) return undefined;
  if (!Array.isArray(components)) return components[key];
  const accepted = new Set(aliases.map((a) => a.toLowerCase()));
  return components.find((c) => [c.key, c.name].some((v) => Boolean(v) && accepted.has((v ?? "").toLowerCase())));
}

const formatUpdateStatus = (status: string) =>
  status.replace(/[-_]+/g, " ").replace(/\b\w/g, (ch) => ch.toUpperCase());

function resolveComponentCurrentVersion(update: GuiUpdateInfo, key: GuiUpdateComponentKey, info: GuiUpdateComponentInfo | undefined): string {
  const fromInfo = info?.currentVersion ?? info?.current_version;
  return fromInfo ?? (key === "gui" ? update.currentVersion : NOT_PROVIDED);
}

const resolveComponentStatus = (info: GuiUpdateComponentInfo | undefined) =>
  !info ? "Metadata unavailable" : info.status ? formatUpdateStatus(info.status) : "Ready";

export function componentRow(update: GuiUpdateInfo, item: (typeof UPDATE_COMPONENTS)[number]) {
  const info = componentInfo(update, item.key, item.aliases);
  return {
    info,
    currentVersion: resolveComponentCurrentVersion(update, item.key, info),
    targetVersion: info?.targetVersion ?? info?.target_version ?? info?.version ?? update.version,
    status: resolveComponentStatus(info),
  };
}

export const hasAvailableUpdate = (s: GuiUpdateState) =>
  s.available !== null && s.status !== "current" && s.status !== "unavailable";

export const channelLabel = (c: GuiUpdateChannel) => (c === "master" ? "master (edge)" : "release (stable)");

export function channelStateFor(state: GuiUpdateState, channel: GuiUpdateChannel) {
  const cs = state.channels[channel];
  if (channel === state.selectedChannel && state.available && state.status !== "unavailable") {
    return { ...cs, available: true, update: state.available, currentVersion: state.currentVersion };
  }
  return cs;
}

export function imageDigest(imageRef: string): string {
  const digest = imageRef.split("@sha256:")[1];
  return digest ? `sha256:${digest.slice(0, 12)}…` : imageRef;
}

export function backendImageTimestamp(timestamp: string | null | undefined): string {
  if (!timestamp) return NOT_PROVIDED;
  const date = new Date(timestamp);
  return Number.isNaN(date.getTime()) ? timestamp : `${date.toISOString().slice(0, 16).replace("T", " ")} UTC`;
}
