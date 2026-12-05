import type { VertebraeModelStatus } from "../../../bindings";

export interface ModelStatusView {
  label: string;
  detail: string;
  /** Whole percent downloaded; only while downloading. */
  percent: number | null;
}

export function describeModelStatus(
  status: VertebraeModelStatus,
  sizeBytes: number
): ModelStatusView {
  switch (status.state) {
    case "not_downloaded":
      return {
        label: "Not downloaded",
        detail: `${formatSize(sizeBytes)} from Hugging Face`,
        percent: null,
      };
    case "downloading": {
      const percent = downloadedPercent(
        status.downloaded_bytes,
        status.total_bytes
      );
      return {
        label: `Downloading · ${percent}%`,
        detail: `${formatSize(status.downloaded_bytes)} of ${formatSize(status.total_bytes)}`,
        percent,
      };
    }
    case "checking":
      return {
        label: "Checking files",
        detail: "Comparing the files with their expected checksums",
        percent: null,
      };
    case "ready":
      return { label: "Ready", detail: status.directory, percent: null };
    case "failed":
      return { label: "Failed", detail: status.reason, percent: null };
  }
}

/** Rounded down, so 100% appears only when every byte has arrived. */
export function downloadedPercent(downloaded: number, total: number): number {
  if (total <= 0) return 0;
  return Math.min(100, Math.max(0, Math.floor((downloaded * 100) / total)));
}

export function formatSize(bytes: number): string {
  if (bytes >= 1e9) return `${(bytes / 1e9).toFixed(1)} GB`;
  if (bytes >= 1e6) return `${(bytes / 1e6).toFixed(0)} MB`;
  return `${Math.ceil(bytes / 1e3)} KB`;
}
