import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { renderHook, waitFor } from "@testing-library/react";
import { createElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { Task } from "../../../bindings";
import { useRunConsoleTasks } from "./useRunConsoleTasks";

const mocks = vi.hoisted(() => ({
  listReady: vi.fn(),
  listen: vi.fn().mockResolvedValue(() => undefined),
}));

vi.mock("../../../bindings", () => ({
  commands: { listReady: mocks.listReady },
  events: {
    taskChangedEvent: { listen: mocks.listen },
    taskRunChangedEvent: { listen: mocks.listen },
    taskRunStepChangedEvent: { listen: mocks.listen },
    taskStepChangedEvent: { listen: mocks.listen },
  },
}));

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return createElement(QueryClientProvider, { client }, children);
}

beforeEach(() => {
  vi.clearAllMocks();
});

describe("useRunConsoleTasks", () => {
  it("loads ready tasks and subscribes to realtime task events", async () => {
    const task = { id: "t1", title: "Do work" } as unknown as Task;
    mocks.listReady.mockResolvedValue({ status: "ok", data: [task] });

    const { result, unmount } = renderHook(() => useRunConsoleTasks(), { wrapper });
    await waitFor(() => { expect(result.current.tasks).toHaveLength(1); });
    expect(result.current.error).toBeNull();
    expect(mocks.listen).toHaveBeenCalledTimes(4);
    unmount();
  });

  it("exposes command error messages", async () => {
    mocks.listReady.mockRejectedValue(new Error("daemon offline"));
    const { result } = renderHook(() => useRunConsoleTasks(), { wrapper });
    await waitFor(() => { expect(result.current.error).toBe("daemon offline"); });
    expect(result.current.tasks).toEqual([]);
  });
});
