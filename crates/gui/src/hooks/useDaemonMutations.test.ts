import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi, type MockInstance } from "vitest";
import type { Daemon, DaemonBootstrap, DaemonBootstrapResult } from "../bindings";
import { queryClient, queryKeys } from "../query";
import { useDaemonMutations } from "./useDaemonMutations";

const mocks = vi.hoisted(() => ({
  createDaemon: vi.fn(),
  renameDaemon: vi.fn(),
  setDaemonMaxConcurrency: vi.fn(),
  clearDaemonMaxConcurrency: vi.fn(),
  unregisterDaemon: vi.fn(),
  rotateDaemonCredentials: vi.fn(),
}));

vi.mock("../bindings", () => ({ commands: mocks }));

const daemon: Daemon = {
  id: "33333333-3333-3333-3333-333333333333",
  status: "pending",
  name: null,
  display_name: "33333333",
  max_concurrency: null,
  enrolled_at: null,
  removed_at: null,
  inserted_at: "2026-09-05T10:00:00+00:00",
  updated_at: "2026-09-05T10:00:00+00:00",
};

const bootstrapResult = (connection_id: string, enrollment_token: string): DaemonBootstrapResult => ({
  connection_id,
  bootstrap: { daemon, enrollment_token, expires_at: "2026-09-05T12:00:00+00:00" },
});

describe("useDaemonMutations", () => {
  let invalidateSpy: MockInstance;

  beforeEach(() => {
    vi.clearAllMocks();
    queryClient.clear();
    queryClient.setQueryData(queryKeys.sacrumConnection(), "identity-a");
    invalidateSpy = vi.spyOn(queryClient, "invalidateQueries").mockResolvedValue();
  });

  it("creates a daemon, handles ambiguous transport, and guards missing/stale connections", async () => {
    mocks.createDaemon.mockResolvedValueOnce({ status: "ok", data: bootstrapResult("identity-a", "dtoken_1") });
    const { result } = renderHook(() => useDaemonMutations());

    let created: DaemonBootstrap | null = null;
    await act(async () => { created = await result.current.createDaemon("Farm bot"); });
    expect(mocks.createDaemon).toHaveBeenCalledWith("identity-a", "Farm bot");
    expect((created as DaemonBootstrap | null)?.enrollment_token).toBe("dtoken_1");
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ["sacrum", "identity-a", "daemons", "fleet"] });

    mocks.createDaemon.mockResolvedValueOnce({
      status: "error",
      error: { kind: "ambiguous_transport", message: "may have been applied" },
    });
    await act(async () => { created = await result.current.createDaemon(null); });
    expect(created).toBeNull();
    expect(result.current.errorKind).toBe("ambiguous_transport");
    expect(invalidateSpy).toHaveBeenCalledWith({ queryKey: ["sacrum", "identity-a", "daemons"] });

    invalidateSpy.mockClear();
    mocks.rotateDaemonCredentials.mockImplementationOnce(() => {
      queryClient.setQueryData(queryKeys.sacrumConnection(), "identity-b");
      return Promise.resolve({ status: "ok", data: bootstrapResult("identity-a", "old") });
    });
    await act(async () => { created = await result.current.rotateDaemonCredentials(daemon.id); });
    expect(created).toBeNull();
    expect(result.current.errorKind).toBe("stale_connection");
    expect(invalidateSpy).not.toHaveBeenCalled();

    queryClient.setQueryData(queryKeys.sacrumConnection(), null);
    let unregistered: Daemon | null = null;
    await act(async () => { unregistered = await result.current.unregisterDaemon(daemon.id); });
    expect(mocks.unregisterDaemon).not.toHaveBeenCalled();
    expect(unregistered).toBeNull();
    expect(result.current.errorKind).toBe("no_backend");
  });

  it("reconciles rename and concurrency mutations in caches and keeps caches on failed unregister", async () => {
    const renamed = { ...daemon, name: "renamed", display_name: "renamed" };
    const capped = { ...renamed, max_concurrency: 6 };
    queryClient.setQueryData(queryKeys.daemons.fleet("identity-a"), [daemon]);
    queryClient.setQueryData(queryKeys.daemons.detail("identity-a", daemon.id), daemon);

    mocks.renameDaemon.mockResolvedValueOnce({ status: "ok", data: { connection_id: "identity-a", daemon: renamed } });
    mocks.setDaemonMaxConcurrency.mockResolvedValueOnce({ status: "ok", data: { connection_id: "identity-a", daemon: capped } });
    mocks.clearDaemonMaxConcurrency.mockResolvedValueOnce({ status: "ok", data: { connection_id: "identity-a", daemon: renamed } });
    mocks.unregisterDaemon.mockResolvedValueOnce({ status: "error", error: { kind: "active_session", message: "busy" } });

    const { result } = renderHook(() => useDaemonMutations());
    await act(async () => { await result.current.renameDaemon(daemon.id, { kind: "set", value: "renamed" }); });
    expect(queryClient.getQueryData(queryKeys.daemons.detail("identity-a", daemon.id))).toEqual(renamed);

    await act(async () => { await result.current.setDaemonMaxConcurrency(daemon.id, 6); });
    expect(mocks.setDaemonMaxConcurrency).toHaveBeenCalledWith("identity-a", daemon.id, 6);
    expect(queryClient.getQueryData(queryKeys.daemons.fleet("identity-a"))).toEqual([capped]);

    await act(async () => { await result.current.clearDaemonMaxConcurrency(daemon.id); });
    expect(mocks.clearDaemonMaxConcurrency).toHaveBeenCalledWith("identity-a", daemon.id);

    await act(async () => { await result.current.unregisterDaemon(daemon.id); });
    expect(queryClient.getQueryData(queryKeys.daemons.fleet("identity-a"))).toEqual([renamed]);
  });

  it("stays busy until every in-flight mutation settles", async () => {
    let resolveCreate!: (v: unknown) => void;
    let resolveRename!: (v: unknown) => void;
    mocks.createDaemon.mockImplementationOnce(() => new Promise((r) => { resolveCreate = r; }));
    mocks.renameDaemon.mockImplementationOnce(() => new Promise((r) => { resolveRename = r; }));

    const { result } = renderHook(() => useDaemonMutations());
    let p1!: Promise<DaemonBootstrap | null>;
    let p2!: Promise<Daemon | null>;
    act(() => {
      p1 = result.current.createDaemon(null);
      p2 = result.current.renameDaemon(daemon.id, { kind: "clear" });
    });
    expect(result.current.isBusy).toBe(true);

    await act(async () => {
      resolveCreate({ status: "ok", data: bootstrapResult("identity-a", "tok") });
      await p1;
    });
    expect(result.current.isBusy).toBe(true);

    await act(async () => {
      resolveRename({ status: "ok", data: { connection_id: "identity-a", daemon } });
      await p2;
    });
    expect(result.current.isBusy).toBe(false);
    expect(result.current.error).toBeNull();
  });
});
