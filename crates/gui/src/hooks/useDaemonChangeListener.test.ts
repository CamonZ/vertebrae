import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { queryClient, queryKeys } from "../query";
import type { Daemon, DaemonChangedEvent, DaemonMetricsEvent } from "../bindings";

const mockGetIdentity = vi.fn<() => Promise<{ status: "ok"; data: string }>>();
let onChanged: ((event: { payload: DaemonChangedEvent }) => void) | null = null;
let onMetrics: ((event: { payload: DaemonMetricsEvent }) => void) | null = null;

vi.mock("../bindings", () => ({
  commands: { getSacrumConnectionIdentity: () => mockGetIdentity() },
  events: {
    daemonChangedEvent: { listen: (cb: (event: { payload: DaemonChangedEvent }) => void) => { onChanged = cb; return Promise.resolve(() => {}); } },
    daemonMetricsEvent: { listen: (cb: (event: { payload: DaemonMetricsEvent }) => void) => { onMetrics = cb; return Promise.resolve(() => {}); } },
  },
}));

import { useDaemonChangeListener } from "./useDaemonChangeListener";

const wrapper = ({ children }: { children: ReactNode }) => createElement(QueryClientProvider, { client: queryClient }, children);
const daemon: Daemon = {
  id: "daemon-1", status: "pending", name: null, display_name: "daemon-1", max_concurrency: null,
  enrolled_at: null, removed_at: null, inserted_at: "2026-09-14T10:00:00Z", updated_at: "2026-09-14T10:00:00Z",
};

describe("useDaemonChangeListener", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    queryClient.clear();
    onChanged = null;
    onMetrics = null;
    mockGetIdentity.mockResolvedValue({ status: "ok", data: "identity-a" });
  });

  it("applies matching CDC events, ignores retired connections, and merges live metrics without phantom daemons", async () => {
    const rendered = renderHook(() => { useDaemonChangeListener(); }, { wrapper });
    await waitFor(() => {
      expect(queryClient.getQueryData(queryKeys.sacrumConnection())).toBe("identity-a");
      expect(onChanged).not.toBeNull();
      expect(onMetrics).not.toBeNull();
    });

    queryClient.setQueryData(queryKeys.daemons.fleet("identity-a"), []);
    onChanged?.({ payload: { connection_id: "identity-old", daemon_id: daemon.id, change_type: "Created", daemon } });
    expect(queryClient.getQueryData(queryKeys.daemons.fleet("identity-a"))).toEqual([]);

    onChanged?.({ payload: { connection_id: "identity-a", daemon_id: daemon.id, change_type: "Created", daemon } });
    expect(queryClient.getQueryData(queryKeys.daemons.fleet("identity-a"))).toEqual([daemon]);

    queryClient.setQueryData(queryKeys.daemons.detail("identity-a", daemon.id), daemon);
    onMetrics?.({ payload: { connection_id: "identity-a", daemon_id: daemon.id, schema_version: 1, metrics: { host: "worker-1", health: "healthy", last_seen_at: "2026-09-18T10:00:00Z" } } });
    expect(queryClient.getQueryData(queryKeys.daemons.fleet("identity-a"))).toEqual([{ ...daemon, host: "worker-1", health: "healthy", last_seen_at: "2026-09-18T10:00:00Z" }]);
    expect(queryClient.getQueryData(queryKeys.daemons.detail("identity-a", daemon.id))).toMatchObject({ display_name: "daemon-1", health: "healthy" });

    onMetrics?.({ payload: { connection_id: "identity-a", daemon_id: "missing-daemon", schema_version: 1, metrics: { health: "healthy" } } });
    expect(queryClient.getQueryData(queryKeys.daemons.fleet("identity-a"))).toHaveLength(1);
    rendered.unmount();
  });
});
