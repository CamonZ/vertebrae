import { afterEach, expect, it, vi } from "vitest";
import { screen, fireEvent, act } from "@testing-library/react";
import { mergeFetchedSessionLogs } from "../query/mergeFetchedSessionLogs";
import { sessionLogs } from "../stores";
import {
  execution,
  executionLogs,
  project,
  renderTrace as renderWith,
  snapshot,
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
  sessionLogs.reset();
  vi.clearAllMocks();
  vi.useRealTimers();
});

const call = (sequence: number, query: string, stream = "root") =>
  snapshot(
    sequence,
    "tool_call",
    {
      name: "Search",
      input: { query },
      status: "running",
    },
    stream
  );
const output = (sequence: number, text: string, status = "running") =>
  snapshot(sequence, "tool_output", { output: text, status });

it("keeps a child disclosure on its original call when history prepends the same id from another stream", async () => {
  const deliver = renderTrace();
  const child = call(2, "child arguments", "child");
  await deliver(child);
  fireEvent.click(screen.getByRole("button", { name: /1 call/ }));
  const disclosure = screen.getByRole("button", { name: /Raw arguments/ });
  fireEvent.click(disclosure);

  const root = call(1, "root arguments");
  const history = mergeFetchedSessionLogs([root], [child], []);
  act(() => {
    sessionLogs.setLogs(execution, history);
  });

  await act(async()=>{ await vi.advanceTimersByTimeAsync(1); });
  const [first, second] = screen.getAllByRole("button", {
    name: /Raw arguments/,
  });
  expect(first).toHaveAttribute("aria-expanded", "false");
  expect(second).toBe(disclosure);
  expect(disclosure).toHaveAttribute("aria-expanded", "true");
  expect(screen.getByLabelText("Raw arguments")).toHaveTextContent(
    "child arguments"
  );
});

it.each(["root", "other"])(
  "keeps the expanded result mounted when history prepends prose from stream %s",
  async (stream) => {
    const deliver = renderTrace();
    const live = [
      snapshot(2, "text", { text: "Existing prose" }),
      call(3, "current"),
      output(4, "current result", "completed"),
    ];
    for (const log of live) await deliver(log);

    const group = screen.getByRole("button", { name: /1 call/ });
    fireEvent.click(group);
    const disclosure = screen.getByRole("button", { name: /Raw arguments/ });
    fireEvent.click(disclosure);
    const result = screen.getByLabelText("Raw recorded result");

    const earlier = snapshot(1, "text", { text: "Earlier prose" }, stream);
    act(() => {
      sessionLogs.setLogs(execution, mergeFetchedSessionLogs([earlier], live, []));
    });

    await act(async()=>{ await vi.advanceTimersByTimeAsync(1); });
    expect(screen.getByText("Earlier prose")).toBeVisible();
    expect(screen.getByRole("button", { name: /1 call/ })).toBe(group);
    expect(screen.getByRole("button", { name: /Raw arguments/ })).toBe(
      disclosure
    );
    expect(disclosure).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByLabelText("Raw recorded result")).toBe(result);
    expect(result).toHaveTextContent("current result");
  }
);

it("keeps a single expanded call through progress, reconnect and persisted replay", async () => {
  const deliver = renderTrace();
  await deliver(call(1, "initial"));
  const group = screen.getByRole("button", { name: /1 call/ });
  fireEvent.click(group);
  const disclosure = screen.getByRole("button", { name: /Raw arguments/ });
  fireEvent.click(disclosure);

  const latest = call(2, "updated");
  await deliver(latest);
  expect(screen.getByLabelText("Raw arguments")).toHaveTextContent("updated");
  const currentLogs = () => executionLogs(sessionLogs.read()) ?? [];
  const before = currentLogs();
  const final = output(5, "complete", "completed");
  for (const [log, expected] of [
    [output(3, "one"), "one"],
    [output(4, "two"), "two"],
    [final, "complete"],
    [{ ...output(3, "one"), id: "redelivery" }, "complete"],
    [output(6, "late"), "complete"],
  ] as const) {
    await deliver(log);
    expect(screen.getByRole("button", { name: /1 call/ })).toBe(group);
    expect(disclosure).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByLabelText("Raw recorded result").textContent).toBe(
      expected
    );
    expect(Boolean(screen.queryByText("Awaiting result"))).toBe(
      expected !== "complete"
    );
  }

  const history = [latest, final];
  const store = sessionLogs;
  act(() => {
    store.setLogs(
      execution,
      mergeFetchedSessionLogs(history, currentLogs(), before)
    );
  });
  expect(project(currentLogs())).toEqual(project(history));
  act(() => {
    store.setLogs(execution, history);
  });
  expect(screen.getByRole("button", { name: /Raw arguments/ })).toBe(
    disclosure
  );
  expect(screen.getByLabelText("Raw recorded result")).toHaveTextContent(
    "complete"
  );
});
