import { afterEach, describe, expect, it, vi } from "vitest";
import { render, screen, fireEvent, act } from "@testing-library/react";
import type { SessionLog } from "../bindings";
import { mergeFetchedSessionLogs } from "../stores/mergeFetchedSessionLogs";
import { useSessionLogStore } from "../stores";
import {
  execution,
  executionLogs,
  project,
  renderTrace as renderWith,
  snapshot,
  Trace,
  type Receive,
} from "../test/liveExecutionTrace";

const { listen } = vi.hoisted(() => ({
  listen: vi
    .fn<(receive: Receive) => Promise<() => void>>()
    .mockResolvedValue(vi.fn()),
}));

vi.mock("../bindings", () => ({
  events: {
    sessionLogCreatedEvent: { listen },
    sessionLogUpdatedEvent: { listen: vi.fn().mockResolvedValue(vi.fn()) },
  },
  commands: {
    analyzeToolActivities: vi
      .fn()
      .mockResolvedValue({ status: "ok", data: [{ operations: [] }] }),
  },
}));

const renderTrace = () => renderWith(listen);

afterEach(() => {
  useSessionLogStore.getState().reset();
  vi.clearAllMocks();
  vi.useRealTimers();
});
describe("interleaved tool items", () => {
  // Sacrum stamps every event of an item with the acceptance time of its
  // first event, to the microsecond (all five land in one millisecond).
  const accepted = (sequence: number) =>
    `2026-03-17T10:00:00.00000${String(sequence)}Z`;
  const event = (
    [sequence, started]: [number, number],
    type: string,
    tool: string,
    data: Record<string, unknown>
  ): SessionLog => ({
    ...snapshot(sequence, type, { tool_call_id: tool, ...data }),
    created_at: accepted(sequence),
    item_started_at: accepted(started),
  });
  const search = (at: [number, number], tool: string, query: string) =>
    event(at, "tool_call", tool, {
      name: "Search",
      input: { query },
      status: "running",
    });
  const finish = (at: [number, number], tool: string) =>
    event(at, "tool_output", tool, {
      output: `${tool} result`,
      status: "completed",
    });
  // Start A, start B, replace A's arguments, finish B, finish A.
  const stream = [
    search([1, 1], "alpha", "alpha draft"),
    search([2, 2], "beta", "beta query"),
    search([3, 1], "alpha", "alpha final"),
    finish([4, 2], "beta"),
    finish([5, 1], "alpha"),
  ];
  // Compaction keeps each finished item's final snapshots: events 2-5.
  const retained = stream.slice(1);

  function expectTranscript() {
    const rows = [
      ...document.querySelectorAll<HTMLElement>(".tool-activity-call"),
    ];
    expect(rows.map((row) => row.dataset.evt)).toEqual([
      expect.stringContaining("alpha"),
      expect.stringContaining("beta"),
    ]);
    const text = (row: HTMLElement | undefined, label: string) =>
      row?.querySelector(`[aria-label="${label}"]`)?.textContent;
    expect(text(rows[0], "Raw arguments")).toContain("alpha final");
    expect(text(rows[0], "Raw recorded result")).toBe("alpha result");
    return rows;
  }

  it("keeps A before B live, on reconnect with overlapping history and on reload", async () => {
    const deliver = renderTrace();
    for (const log of stream.slice(0, 1)) await deliver(log);
    fireEvent.click(screen.getByRole("button", { name: /1 call/ }));
    const toggle = screen.getByRole("button", {
      name: /Raw arguments and recorded result/,
    });
    fireEvent.click(toggle);
    const alpha = toggle.closest("li");
    const expectAnchored = () => {
      expect(document.querySelector(".tool-activity-call")).toBe(alpha);
      expect(toggle).toHaveAttribute("aria-expanded", "true");
    };

    for (const log of stream.slice(1)) {
      await deliver(log);
      expectAnchored();
    }
    expectTranscript();
    const liveProjection = project(stream);

    const store = useSessionLogStore.getState();
    const current = executionLogs(store) ?? [];
    for (const logs of [
      mergeFetchedSessionLogs(retained, current, current),
      retained,
    ]) {
      act(() => {
        store.setLogs(execution, logs);
      });
      expectTranscript();
      expectAnchored();
      expect(project(logs)).toEqual(liveProjection);
    }
  });

  it("renders a clean reload of only the retained rows as A then B", () => {
    useSessionLogStore.getState().setLogs(execution, retained);
    render(<Trace />);
    fireEvent.click(screen.getByRole("button", { name: /2 calls/ }));
    for (const toggle of screen.getAllByRole("button", {
      name: /Raw arguments and recorded result/,
    }))
      fireEvent.click(toggle);
    const [, beta] = expectTranscript();
    expect(beta).toHaveTextContent("beta query");
    expect(beta).toHaveTextContent("beta result");
  });
});
