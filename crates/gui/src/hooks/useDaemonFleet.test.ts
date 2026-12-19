import { describe, it, expect, vi, beforeEach } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { queryClient, queryKeys } from "../query";
import type { Daemon, DaemonFleetSnapshot } from "../bindings";

const mockGetIdentity = vi.fn<() => Promise<{ status: "ok"; data: string | null }>>();
const mockListFleet = vi.fn<(id: string) => Promise<{ status: "ok"; data: DaemonFleetSnapshot }>>();
vi.mock("../bindings", () => ({ commands: { getSacrumConnectionIdentity: () => mockGetIdentity(), listDaemonFleet: (id: string) => mockListFleet(id) } }));

import { useDaemonFleet } from "./useDaemonFleet";

const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client: queryClient }, children);
const daemon: Daemon = {
  id: "33333333-3333-3333-3333-333333333333", status: "pending", name: null, display_name: "33333333",
  max_concurrency: null, enrolled_at: null, removed_at: null, inserted_at: "2026-09-05T10:00:00+00:00", updated_at: "2026-09-05T10:00:00+00:00",
};
const snap = (connection_id: string): DaemonFleetSnapshot => ({ connection_id, daemons: [daemon] });

describe("useDaemonFleet", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    queryClient.clear();
    mockGetIdentity.mockResolvedValue({ status: "ok", data: "identity-a" });
  });

  it("lists fleet for active connection and skips fetch when disconnected", async () => {
    mockListFleet.mockResolvedValue({ status: "ok", data: snap("identity-a") });
    const active = renderHook(() => useDaemonFleet(), { wrapper });
    await waitFor(() => { expect(active.result.current.isLoading).toBe(false); });
    expect(active.result.current).toMatchObject({ daemons: [daemon], connectionId: "identity-a", error: null });
    expect(mockListFleet).toHaveBeenCalledExactlyOnceWith("identity-a");
    active.unmount();

    queryClient.clear();
    mockListFleet.mockClear();
    mockGetIdentity.mockResolvedValue({ status: "ok", data: null });
    const offline = renderHook(() => useDaemonFleet(), { wrapper });
    await waitFor(() => { expect(offline.result.current.isLoading).toBe(false); });
    expect(mockListFleet).not.toHaveBeenCalled();
    expect(offline.result.current.daemons).toEqual([]);
    expect(offline.result.current.error).toContain("No Sacrum backend connection");
  });

  it.each(["retired", "mismatch"] as const)("rejects stale fleet response on %s connection", async (mode) => {
    if (mode === "retired") {
      mockListFleet.mockImplementation(() => { queryClient.setQueryData(queryKeys.sacrumConnection(), "identity-b"); return Promise.resolve({ status: "ok", data: snap("identity-a") }); });
    } else {
      mockListFleet.mockResolvedValue({ status: "ok", data: snap("identity-z") });
    }
    const { result } = renderHook(() => useDaemonFleet(), { wrapper });
    await waitFor(() => { expect(result.current.error).toBeTruthy(); });
    expect(result.current).toMatchObject({ daemons: [], errorKind: "stale_connection" });
    expect(result.current.error).toContain("connection changed");
    expect(queryClient.getQueryData(["sacrum", "identity-a", "daemons", "fleet"])).toBeUndefined();
    expect(queryClient.getQueryData(["sacrum", "identity-b", "daemons", "fleet"])).toBeUndefined();
  });
});
