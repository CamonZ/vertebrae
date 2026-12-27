import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  canSendChatCommandsNow,
  setDaemonConnectionStateForTest,
  waitForChatCommandsReady,
} from "./useDaemonConnectionState";

describe("waitForChatCommandsReady", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    setDaemonConnectionStateForTest(null);
  });

  afterEach(() => {
    setDaemonConnectionStateForTest(null);
    vi.useRealTimers();
  });

  it("returns false after timeout when daemon stays reconnecting and cleans up listeners", async () => {
    setDaemonConnectionStateForTest({ kind: "reconnecting", attempt: 1 });
    expect(canSendChatCommandsNow()).toBe(false);

    const waiting = waitForChatCommandsReady({ timeoutMs: 20 });
    await vi.advanceTimersByTimeAsync(20);
    expect(await waiting).toBe(false);

    // Subsequent transition after timeout settles cleanly without error.
    setDaemonConnectionStateForTest({ kind: "connected", epoch: 1 });
    expect(canSendChatCommandsNow()).toBe(true);
  });
});
