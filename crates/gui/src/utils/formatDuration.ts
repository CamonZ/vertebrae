export function formatDurationMs(diffMs: number): string {
  const totalSeconds = Math.floor(Math.max(0, diffMs) / 1000);
  if (totalSeconds < 60) return `${String(totalSeconds)}s`;
  const minutes = Math.floor(totalSeconds / 60);
  const seconds = totalSeconds % 60;
  if (minutes < 60) return seconds > 0 ? `${String(minutes)}m ${String(seconds)}s` : `${String(minutes)}m`;
  const hours = Math.floor(minutes / 60);
  const rem = minutes % 60;
  return rem > 0 ? `${String(hours)}h ${String(rem)}m` : `${String(hours)}h`;
}

export function formatElapsed(elapsedMs: number): string {
  const minutes = Math.floor(Math.max(0, elapsedMs) / 60_000);
  const hours = Math.floor(minutes / 60);

  if (minutes < 1) return "<1m";
  if (hours < 1) return `${String(minutes)}m`;
  return hours < 24 ? `${String(hours)}h` : `${String(Math.floor(hours / 24))}d`;
}

export function formatDuration(startedAt: string | undefined, completedAt: string | null | undefined): string {
  if (!startedAt) return "";
  const end = completedAt ? new Date(completedAt).getTime() : Date.now();
  return formatDurationMs(end - new Date(startedAt).getTime());
}
