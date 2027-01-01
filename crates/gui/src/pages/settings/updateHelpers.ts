import type { BackendUpdateChannel } from "../../stores/localBackendUpdateStore";

export const NOT_PROVIDED = "Not provided";

export const channelLabel = (c: BackendUpdateChannel) => (c === "master" ? "master (edge)" : "release (stable)");

export function imageDigest(imageRef: string): string {
  const digest = imageRef.split("@sha256:")[1];
  return digest ? `sha256:${digest.slice(0, 12)}…` : imageRef;
}

export function backendImageTimestamp(timestamp: string | null | undefined): string {
  if (!timestamp) return NOT_PROVIDED;
  const date = new Date(timestamp);
  return Number.isNaN(date.getTime()) ? timestamp : `${date.toISOString().slice(0, 16).replace("T", " ")} UTC`;
}
