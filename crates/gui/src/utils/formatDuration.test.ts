import { describe, it, expect, vi, afterEach } from "vitest";
import { formatDuration } from "./formatDuration";

describe("formatDuration", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
  });

  it.each<[string | undefined, string | null, string]>([
    [undefined, null, ""],
    ["2025-01-01T12:00:00Z", "2025-01-01T12:00:45Z", "45s"],
    ["2025-01-01T12:00:00Z", "2025-01-01T12:00:00Z", "0s"],
    ["2025-01-01T12:00:00Z", "2025-01-01T12:02:34Z", "2m 34s"],
    ["2025-01-01T12:00:00Z", "2025-01-01T12:05:00Z", "5m"],
    ["2025-01-01T12:00:00Z", "2025-01-01T13:12:00Z", "1h 12m"],
    ["2025-01-01T12:00:00Z", "2025-01-01T14:00:00Z", "2h"],
  ])("formats %s..%s as %s", (started, completed, expected) => {
    expect(formatDuration(started, completed)).toBe(expected);
  });

  it("uses current time when completedAt is null", () => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date("2025-01-01T12:01:30Z"));
    expect(formatDuration("2025-01-01T12:00:00Z", null)).toBe("1m 30s");
  });
});
