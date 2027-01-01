import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  CHECK_INTERVAL_MS,
  adoptLocalBackend,
  applyApprovedLocalBackendUpdate,
  checkLocalBackendUpdate,
  startLocalBackendUpdateChecks,
} from "./localBackendUpdate";
import { useNotificationStore } from "./stores";
import {
  resetLocalBackendUpdateState,
  useLocalBackendUpdateStore,
  type LocalBackendUpdateInfo,
} from "./stores/localBackendUpdateStore";
import { resetApplicationNoticesForTests } from "./utils/applicationNotice";

vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));

const invokeMock = vi.mocked(invoke);

describe("local backend updates", () => {
  beforeEach(() => {
    invokeMock.mockReset();
    resetLocalBackendUpdateState();
    resetApplicationNoticesForTests();
    useNotificationStore.setState({ notifications: [], isPanelOpen: false });
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("checks the configured local backend without applying an image update", async () => {
    invokeMock.mockResolvedValue({
      configured: true,
      channel: "release",
      current_image_ref:
        "ghcr.io/camonz/sacrum@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
      current_generated_at: "2026-08-20T00:00:00Z",
      latest: {
        channel: "release",
        version: "0.4.0",
        build: "backend-build",
        image_ref:
          "ghcr.io/camonz/sacrum@sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
        generated_at: "2026-08-21T00:00:00Z",
      },
      available: true,
    });

    await expect(checkLocalBackendUpdate()).resolves.toEqual({
      management: "managed_local",
      configured: true,
      channel: "release",
      currentVersion: null,
      currentBuild: null,
      currentImageRef:
        "ghcr.io/camonz/sacrum@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
      currentImageCreatedAt: "2026-08-20T00:00:00Z",
      update: {
        channel: "release",
        currentImageRef:
          "ghcr.io/camonz/sacrum@sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        currentImageCreatedAt: "2026-08-20T00:00:00Z",
        version: "0.4.0",
        build: "backend-build",
        imageRef:
          "ghcr.io/camonz/sacrum@sha256:fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210",
        generatedAt: "2026-08-21T00:00:00Z",
      },
      adoptionMessage: null,
      diagnostic: null,
      error: null,
    });
    expect(invokeMock).toHaveBeenCalledWith("check_local_backend_update");
  });

  it("reports an adoptable loopback legacy backend without auto-adopting it", async () => {
    invokeMock.mockResolvedValue({
      management: "adoptable_legacy",
      configured: true,
      channel: null,
      current_image_ref: null,
      latest: null,
      available: false,
      adoption_message:
        "Confirm adoption to preserve the PostgreSQL 17 volume.",
      diagnostic: null,
    });

    await expect(checkLocalBackendUpdate()).resolves.toMatchObject({
      management: "adoptable_legacy",
      configured: true,
      adoptionMessage: "Confirm adoption to preserve the PostgreSQL 17 volume.",
      diagnostic: null,
      update: null,
    });
    expect(invokeMock).toHaveBeenCalledTimes(1);
  });

  it("confirms adoption explicitly and refreshes the managed backend status", async () => {
    const adoptionResult = {
      status: "ready" as const,
      backend_url: "http://127.0.0.1:8000",
      adoption_message: null,
    };
    const managedStatus = {
      management: "managed_local",
      configured: true,
      channel: "release",
      current_version: "0.4.0",
      current_build: "backend-build",
      current_image_ref: "current-image",
      current_generated_at: "2026-08-21T00:00:00Z",
      latest: null,
      available: false,
      adoption_message: null,
      diagnostic: null,
    };
    invokeMock
      .mockResolvedValueOnce(adoptionResult)
      .mockResolvedValueOnce(managedStatus);

    await expect(adoptLocalBackend()).resolves.toEqual(adoptionResult);

    expect(invokeMock).toHaveBeenNthCalledWith(1, "adopt_local_backend", {
      confirmed: true,
    });
    expect(invokeMock).toHaveBeenNthCalledWith(2, "check_local_backend_update");
    expect(invokeMock).not.toHaveBeenCalledWith(
      "initialize_project",
      expect.anything()
    );
    expect(useLocalBackendUpdateStore.getState()).toMatchObject({
      management: "managed_local",
      currentVersion: "0.4.0",
      adoption: {
        status: "success",
      },
    });
  });

  it("reports a volume-only or unsafe legacy backend as recovery-required", async () => {
    invokeMock.mockResolvedValue({
      management: "adoption_recovery_required",
      configured: true,
      channel: null,
      current_image_ref: null,
      latest: null,
      available: false,
      adoption_message: null,
      diagnostic: {
        code: "legacy_host_port_required",
        retryable: false,
        message: "Provide the prior host port; existing data was preserved.",
      },
    });

    await expect(checkLocalBackendUpdate()).resolves.toMatchObject({
      management: "adoption_recovery_required",
      configured: true,
      diagnostic: {
        code: "legacy_host_port_required",
        retryable: false,
      },
      update: null,
    });
  });

  it("keeps Docker detection errors out of the adoption action branch", async () => {
    invokeMock.mockResolvedValue({
      management: "adoption_recovery_required",
      configured: true,
      channel: null,
      current_image_ref: null,
      latest: null,
      available: false,
      adoption_message: null,
      diagnostic: {
        code: "docker_unavailable",
        retryable: true,
        message: "Start Docker Desktop and check again; no resources were changed.",
      },
    });

    await expect(checkLocalBackendUpdate()).resolves.toMatchObject({
      management: "adoption_recovery_required",
      diagnostic: {
        code: "docker_unavailable",
        retryable: true,
      },
      update: null,
    });
  });

  it("keeps remote and absent backend statuses distinct", async () => {
    for (const status of [
      {
        management: "external",
        configured: true,
        channel: null,
        current_image_ref: null,
        latest: null,
        available: false,
      },
      {
        management: "not_configured",
        configured: false,
        channel: null,
        current_image_ref: null,
        latest: null,
        available: false,
      },
    ]) {
      invokeMock.mockResolvedValueOnce(status);
      await expect(checkLocalBackendUpdate()).resolves.toMatchObject({
        management: status.management,
        configured: status.configured,
        update: null,
      });
    }
  });

  it("applies a local backend image only after explicit approval", async () => {
    const update: LocalBackendUpdateInfo = {
      channel: "release",
      currentImageRef: "current-image",
      currentImageCreatedAt: "2026-08-20T00:00:00Z",
      version: "0.4.0",
      build: "backend-build",
      imageRef: "target-image",
      generatedAt: "2026-08-21T00:00:00Z",
    };
    const result = {
      channel: "release",
      version: "0.4.0",
      build: "backend-build",
      image_ref: "target-image",
      generated_at: "2026-08-21T00:00:00Z",
    };
    invokeMock.mockResolvedValue(result);

    await expect(applyApprovedLocalBackendUpdate(update)).resolves.toEqual({
      channel: "release",
      version: "0.4.0",
      build: "backend-build",
      image_ref: "target-image",
      generated_at: "2026-08-21T00:00:00Z",
    });
    expect(invokeMock).toHaveBeenCalledWith(
      "apply_approved_local_backend_update",
      {
        approved: true,
        channel: "release",
        version: "0.4.0",
        build: "backend-build",
        imageRef: "target-image",
      }
    );
    expect(useLocalBackendUpdateStore.getState().apply).toEqual({
      status: "success",
      result,
    });
  });

  it("checks at the start and every 15 minutes, and notifies once per version", async () => {
    vi.useFakeTimers();
    const offer = (version: string) => ({
      configured: true,
      channel: "release",
      current_image_ref: "current-image",
      latest: { channel: "release", version, build: "b", image_ref: "image" },
      available: true,
    });
    const messages = () =>
      useNotificationStore.getState().notifications.map((each) => each.message);

    invokeMock.mockResolvedValue(offer("0.4.0"));
    const stop = startLocalBackendUpdateChecks();
    await vi.advanceTimersByTimeAsync(CHECK_INTERVAL_MS - 1);
    expect(invokeMock).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(invokeMock).toHaveBeenCalledTimes(2);
    expect(messages()).toEqual(["Local backend 0.4.0 is available."]);

    // A failed check keeps what is known.
    invokeMock.mockRejectedValue(new Error("offline"));
    await vi.advanceTimersByTimeAsync(CHECK_INTERVAL_MS);
    expect(useLocalBackendUpdateStore.getState()).toMatchObject({
      update: { version: "0.4.0" },
      error: "offline",
      checking: false,
    });

    invokeMock.mockResolvedValue(offer("0.5.0"));
    await vi.advanceTimersByTimeAsync(CHECK_INTERVAL_MS);
    expect(messages()).toHaveLength(2);

    stop();
    await vi.advanceTimersByTimeAsync(CHECK_INTERVAL_MS * 2);
    expect(invokeMock).toHaveBeenCalledTimes(4);
  });
});
