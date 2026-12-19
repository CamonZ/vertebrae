export type ChangeStatus = "added" | "modified" | "deleted" | "renamed";

export type MarkerReason =
  | "binary"
  | "too_large"
  | "baseline_unavailable"
  | "patch_limit"
  | "unreadable";

export interface ChangedFile {
  path: string;
  oldPath?: string;
  status: ChangeStatus;
  marker?: MarkerReason;
  additions?: number;
  deletions?: number;
}

export interface WorktreeDelta {
  patch: string;
  files: ChangedFile[];
  aggregate: boolean;
  overlapping: boolean;
}

const STATUSES: readonly string[] = ["added", "modified", "deleted", "renamed"];
const MARKERS: readonly string[] = [
  "binary",
  "too_large",
  "baseline_unavailable",
  "patch_limit",
  "unreadable",
];

export const MARKER_TEXT: Record<MarkerReason, string> = {
  binary: "Binary file — diff not shown",
  too_large: "File too large — diff not shown",
  baseline_unavailable: "Baseline unavailable — diff not shown",
  patch_limit: "Patch size limit reached — diff not shown",
  unreadable: "File unreadable — diff not shown",
};

const isRecord = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

function tallyLine(cur: { additions: number; deletions: number }, line: string): void {
  if (line.startsWith("+")) cur.additions += 1;
  else if (line.startsWith("-")) cur.deletions += 1;
}

export function countPatchLines(patch: string): Map<string, { additions: number; deletions: number }> {
  const counts = new Map<string, { additions: number; deletions: number }>();
  let current: { additions: number; deletions: number } | null = null;
  let inHunk = false;
  for (const line of patch.split("\n")) {
    if (line.startsWith("diff --git ")) {
      current = { additions: 0, deletions: 0 };
      inHunk = false;
      const newPath = /^diff --git a\/(.+) b\/(.+)$/.exec(line)?.at(2);
      if (newPath) counts.set(newPath, current);
    } else if (current && line.startsWith("@@")) {
      inHunk = true;
    } else if (current && inHunk) {
      tallyLine(current, line);
    }
  }
  return counts;
}

function parseMarker(raw: unknown): MarkerReason | null | undefined {
  if (raw === undefined || raw === null) return undefined;
  if (!isRecord(raw)) return null;
  const reason = raw.reason;
  return typeof reason === "string" && MARKERS.includes(reason) ? (reason as MarkerReason) : null;
}

function parseChangedFile(
  raw: unknown,
  counts: Map<string, { additions: number; deletions: number }>
): ChangedFile | null {
  if (!isRecord(raw) || typeof raw.path !== "string" || !raw.path) return null;
  if (typeof raw.status !== "string" || !STATUSES.includes(raw.status)) return null;
  const marker = parseMarker(raw.marker);
  if (marker === null) return null;
  const c = marker === undefined ? counts.get(raw.path) : undefined;
  return {
    path: raw.path,
    status: raw.status as ChangeStatus,
    ...(typeof raw.old_path === "string" && raw.old_path ? { oldPath: raw.old_path } : {}),
    ...(marker !== undefined ? { marker } : {}),
    ...(c ? { additions: c.additions, deletions: c.deletions } : {}),
  };
}

export function parseWorktreeDelta(payload: unknown): WorktreeDelta | null {
  if (!isRecord(payload) || !Array.isArray(payload.files)) return null;
  const patch = typeof payload.patch === "string" ? payload.patch : "";
  const counts = countPatchLines(patch);
  const files: ChangedFile[] = [];
  for (const raw of payload.files) {
    const file = parseChangedFile(raw, counts);
    if (!file) return null;
    files.push(file);
  }
  if (files.length === 0 && patch.trim().length === 0) return null;
  return { patch, files, aggregate: payload.aggregate === true, overlapping: payload.overlapping === true };
}
