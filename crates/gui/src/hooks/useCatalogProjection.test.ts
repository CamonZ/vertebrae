import { act, renderHook, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const mocks = vi.hoisted(() => ({
  refresh: vi.fn(),
  apply: vi.fn(),
  generation: 1,
  handlers: new Map<string, (event: { payload: unknown }) => void>(),
  unlisten: vi.fn(),
  deliver: vi.fn(),
}));

vi.mock("../bindings", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../bindings")>()),
  commands: { deliverLocalChatCatalogOutbox: mocks.deliver },
}));
vi.mock("../localServerClient", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../localServerClient")>()),
  makeLocalServerEvent: (name: string) => ({
    listen: (handler: (event: { payload: unknown }) => void) => {
      mocks.handlers.set(name, handler);
      return Promise.resolve(mocks.unlisten);
    },
  }),
}));
vi.mock("../query/localChatSessionQueries", () => ({
  recoverCatalog: mocks.refresh,
  applyCatalogEntries: mocks.apply,
}));
vi.mock("../stores/projectSelection", () => ({
  useProjectScopeGeneration: () => mocks.generation,
  isCurrentProjectScopeGeneration: (value: number) => value === mocks.generation,
}));

import { useCatalogProjection } from "./useCatalogProjection";

const emit = (name: string, payload: unknown) => {
  act(() => { mocks.handlers.get(name)?.({ payload }); });
};

describe("useCatalogProjection", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    mocks.generation = 1;
    mocks.handlers.clear();
    mocks.refresh.mockResolvedValue(undefined);
    mocks.deliver.mockResolvedValue({ status: "ok", data: null });
  });

  it("leaves delivery to the daemon on startup/connect, recovers on reconnect & fallback events, and retries after error", async () => {
    const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
    mocks.refresh.mockRejectedValueOnce(new Error("secret transcript"));

    renderHook(useCatalogProjection);
    expect(mocks.deliver).not.toHaveBeenCalled();
    expect(mocks.refresh).not.toHaveBeenCalled();

    emit("daemon-connection-state-event", { kind: "connected" });
    expect(mocks.deliver).not.toHaveBeenCalled();
    expect(mocks.refresh).not.toHaveBeenCalled();

    emit("daemon-connection-state-event", { kind: "reconnecting" });
    emit("daemon-connection-state-event", { kind: "connected" });
    await waitFor(() => { expect(warn).toHaveBeenCalledWith("[ChatCatalogSync] recovery_failed"); });

    emit("chat-catalog-changed", "");
    await waitFor(() => { expect(mocks.refresh).toHaveBeenCalledTimes(2); });
    emit("review-thread-catalog-recovery-needed", { projectId: "project" });
    await waitFor(() => { expect(mocks.refresh).toHaveBeenCalledTimes(3); });
    expect(mocks.refresh).toHaveBeenLastCalledWith(expect.any(Function), "loadLocalChatSessionIndex");
    warn.mockRestore();
  });

  it("coalesces duplicate invalidations during an in-flight recovery and retires guards on scope/unmount", async () => {
    let finish!: () => void;
    mocks.refresh.mockImplementationOnce(() => new Promise<void>((r) => { finish = r; }));

    const { rerender, unmount } = renderHook(useCatalogProjection);
    act(() => {
      for (let n = 0; n < 10; n++) mocks.handlers.get("chat-catalog-changed")?.({ payload: "" });
    });
    expect(mocks.refresh).toHaveBeenCalledTimes(1);
    const oldGuard = mocks.refresh.mock.calls.at(0)?.at(0) as (() => boolean) | undefined;
    expect(oldGuard?.()).toBe(true);

    act(() => { finish(); });
    await waitFor(() => { expect(mocks.refresh).toHaveBeenCalledTimes(2); });

    mocks.generation = 2;
    rerender();
    expect(oldGuard?.()).toBe(false);

    emit("chat-catalog-changed", "");
    const newGuard = mocks.refresh.mock.calls.at(-1)?.at(0) as (() => boolean) | undefined;
    expect(newGuard?.()).toBe(true);

    unmount();
    expect(newGuard?.()).toBe(false);
    await waitFor(() => { expect(mocks.unlisten).toHaveBeenCalledTimes(8); });
  });

  it("applies CDC entries incrementally and drops entries for retired scopes", () => {
    const { rerender } = renderHook(useCatalogProjection);
    const stale = mocks.handlers.get("chat-catalog-entry-changed");
    const session = { id: "chat", label: "Remote" };

    emit("chat-catalog-entry-changed", { sessionId: "chat", session });
    emit("chat-catalog-entry-changed", { sessionId: "gone", session: null });
    expect(mocks.apply).toHaveBeenNthCalledWith(1, [{ id: "chat", session }]);
    expect(mocks.apply).toHaveBeenNthCalledWith(2, [{ id: "gone", session: null }]);
    expect(mocks.refresh).not.toHaveBeenCalled();

    mocks.apply.mockClear();
    mocks.generation = 2;
    rerender();
    act(() => { stale?.({ payload: { sessionId: "chat", session: null } }); });
    expect(mocks.apply).not.toHaveBeenCalled();
  });
});
