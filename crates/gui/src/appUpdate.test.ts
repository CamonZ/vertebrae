import { invoke } from "@tauri-apps/api/core";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { reconcileUpdateAfterRestart, updateRequest } from "./appUpdate";
import { useNotificationStore } from "./stores";
import { EVERY_PROGRESS, OFFER, updateStatus } from "./test/updateStatus";
import { resetApplicationNoticesForTests } from "./utils/applicationNotice";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));

const invokeMock = vi.mocked(invoke);

describe("updateRequest", () => {
  it("asks for a restart only while the open app is in the way", () => {
    const restarts = EVERY_PROGRESS.filter(
      (progress) => updateRequest(updateStatus({ progress }))?.kind === "restart"
    );
    expect(restarts).toEqual([
      { state: "waiting", version: OFFER.version, reason: "open_app" },
    ]);
  });

  it("offers a version only while no update is unfinished", () => {
    const offers = EVERY_PROGRESS.filter(
      (progress) =>
        updateRequest(updateStatus({ progress, available: OFFER }))?.kind ===
        "install"
    );
    expect(offers.map(({ state }) => state)).toEqual([
      "none",
      "installed",
      "failed",
      "rolled_back",
      "held",
    ]);
  });
});

describe("reconcileUpdateAfterRestart", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    resetApplicationNoticesForTests();
    useNotificationStore.setState({ notifications: [], isPanelOpen: false });
  });

  it("reconciles post-restart journal silently on healthy startup", async () => {
    invokeMock.mockResolvedValueOnce(null);

    await expect(
      reconcileUpdateAfterRestart({
        workspaceRestored: true,
        ipcConnected: true,
      })
    ).resolves.toBeNull();

    expect(invokeMock).toHaveBeenCalledTimes(1);
    expect(invokeMock).toHaveBeenCalledWith("reconcile_update_after_restart", {
      expectedVersion: null,
      workspaceRestored: true,
      ipcConnected: true,
    });
    expect(useNotificationStore.getState().notifications).toHaveLength(0);
  });

  it("surfaces actionable recovery notification on interrupted restart without relaunching", async () => {
    const notice = {
      transaction_id: "tx-interrupted-42",
      phase: "manual",
      message: "The previous update installed, but the automatic restart was interrupted.",
      recovery_steps: ["Quit and reopen Vertebrae manually."],
    };
    invokeMock.mockResolvedValue(notice);

    await expect(reconcileUpdateAfterRestart()).resolves.toEqual(notice);
    await expect(reconcileUpdateAfterRestart()).resolves.toEqual(notice);

    const notifications = useNotificationStore.getState().notifications;
    expect(notifications).toHaveLength(1);
    expect(notifications[0]?.type).toBe("warning");
    expect(notifications[0]?.message).toContain("automatic restart was interrupted");
    expect(notifications[0]?.message).toContain("Quit and reopen Vertebrae manually.");
    expect(invokeMock.mock.calls.map(([command]) => command)).toEqual([
      "reconcile_update_after_restart",
      "reconcile_update_after_restart",
    ]);
  });
});
