import type { SourceLocation } from "../../shared/EvidenceNavigationContext";

/** Lines to select and scroll to in a full-file document. */
export interface FileReveal {
  path: string;
  line: number;
  endLine: number;
  column?: number;
  /** Distinguishes repeated reveals of the same lines. */
  nonce: number;
}

/** A working-copy reference to open as a file. */
export interface WorkingSource extends SourceLocation {
  nonce: number;
}

/**
 * The lines a working-copy reference names. Old-side lines are numbered as
 * before the change, so the working copy cannot show them.
 */
export function revealOf({ path, line, endLine, column, side, nonce }: WorkingSource): FileReveal | null {
  if (line === undefined || side === "old") return null;

  return {
    path,
    line,
    endLine: Math.max(endLine ?? line, line),
    ...(column !== undefined ? { column } : {}),
    nonce,
  };
}
