/**
 * Renders the run log records the daemon delivers and stores. The fixtures are
 * checked against a real daemon by run_logs.feature in daemon acceptance.
 */
import { act, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  commands,
  type RunLogPage,
  type SessionLog,
  type StepExecution,
} from "../../../bindings";
import claude from "../../../test/fixtures/runLogs.claude.json";
import codex from "../../../test/fixtures/runLogs.codex.json";
import equalMessages from "../../../test/fixtures/runLogs.equal-messages.json";
import execute from "../../../test/fixtures/runLogs.execute.json";
import {
  createMockStepExecution,
  createMockTask,
  createMockTaskRun,
} from "../../../test/test-utils";
import { RunPaneWindow } from "./RunChatPane";

type Handler = (payload: unknown) => void;
const listeners = vi.hoisted(() => new Map<string, Handler>());
vi.mock("../../../hooks/useRetainedEventListener", () => ({
  useRetainedEventListener: (name: string, handler: Handler) => {
    listeners.set(name, handler);
  },
}));
vi.mock("../../../hooks", () => ({
  useTask: () => ({
    task: createMockTask({ id: "task-1" }),
    isLoading: false,
    error: null,
  }),
}));

interface Fixture {
  output: string | null;
  token_usage: NonNullable<StepExecution["token_usage"]>;
  records: { stored: boolean; event: { timestamp: string } }[];
}

const scope = { project_id: "project-1", connection_id: "local" };
const run = createMockTaskRun({
  id: "run-1",
  latest_step_execution_id: "exec-1",
});
const pane = {
  id: "pane-run",
  kind: "run" as const,
  taskId: "task-1",
  runId: "run-1",
  focusThreadId: null,
  scrollRequest: null,
  scope,
};

const emit = (name: string, payload: object) => {
  act(() => {
    listeners.get(name)?.({ scope, ...payload });
  });
};

/** A run whose execution delivers `fixture` record by record. */
function replay(fixture: Fixture, stepType: string) {
  const running = createMockStepExecution({
    id: "exec-1",
    task_run_id: "run-1",
    step_type: stepType,
  });
  const finished: StepExecution = {
    ...running,
    status: "completed",
    output: fixture.output,
    token_usage: fixture.token_usage,
  };
  const logs = fixture.records.map(
    ({ event }, index): SessionLog => ({
      id: `log-${String(index)}`,
      step_execution_id: "exec-1",
      format: "harness",
      content: JSON.stringify(event),
      created_at: event.timestamp,
    })
  );
  const page = (execution: StepExecution, saved: SessionLog[]): RunLogPage => ({
    task_run: run,
    has_more: false,
    next_cursor: null,
    entries: [...saved].reverse().map((log) => ({
      step_execution: execution,
      session_log: {
        id: log.id ?? "",
        step_execution_id: "exec-1",
        content: log.content,
        format: "harness",
        oversized: false,
        content_bytes: log.content.length,
        logical_key: null,
        item_started_at: null,
        inserted_at: log.created_at,
        updated_at: log.created_at,
      },
    })),
  });
  const read = vi
    .spyOn(commands, "getRunLogPage")
    .mockResolvedValue({ status: "ok", data: page(running, []) });
  const change = (execution: StepExecution) => {
    emit("stepExecutionChangedEvent", { task_run_id: "run-1", execution });
  };
  return {
    logs,
    async start() {
      await waitFor(() => {
        expect(screen.getByTestId("run-pane-empty")).toBeInTheDocument();
      });
      change(running);
    },
    deliver(log: SessionLog) {
      emit("sessionLogCreatedEvent", {
        log_id: log.id,
        step_execution_id: "exec-1",
        session_log: log,
      });
    },
    finish() {
      const saved = logs.filter((_, index) => fixture.records[index]?.stored);
      read.mockResolvedValue({ status: "ok", data: page(finished, saved) });
      change(finished);
    },
  };
}

const openPane = () =>
  render(
    <RunPaneWindow pane={pane} focusPane={vi.fn()} closeChatPanel={vi.fn()} />
  );

const squash = (text: string | null) =>
  (text ?? "").replace(/\s+/g, " ").trim();
/** Messages and tool calls in the order the reader sees them. */
const rows = () =>
  [
    ...document.querySelectorAll(
      ".evrow--agent .evprose, .tool-activity-label"
    ),
  ].map((element) => squash(element.textContent));
const occurrences = (text: string) =>
  squash(screen.getByTestId("run-pane-scroll").textContent).split(text).length -
  1;

const STREAMED = [
  "stream-alpha",
  "stream-alpha stream-beta",
  "stream-alpha stream-beta stream-gamma",
];
const WHOLE = "stream-alpha stream-beta stream-gamma";

describe("run log rendering", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    listeners.clear();
  });

  it.each([
    // Claude reports a separate result, so its message stays beside the output.
    {
      harness: "claude",
      fixture: claude,
      messages: [WHOLE],
      usage: ["120 raw", "300 cache", "45 out"],
    },
    // Codex's output is its final message, which folds into the output card.
    {
      harness: "codex",
      fixture: codex,
      messages: [],
      usage: ["220 raw", "160 cache", "35 out"],
    },
  ])(
    "grows one $harness message, then shows it once with its usage",
    async ({ fixture, messages, usage }) => {
      const source = replay(fixture, "llm_inference");
      const view = openPane();
      await source.start();

      const seen: string[][] = [];
      for (const log of source.logs) {
        source.deliver(log);
        source.deliver(log);
        if (rows().length > 0 && rows().join() !== seen.at(-1)?.join())
          seen.push(rows());
      }
      expect(seen).toEqual(STREAMED.map((text) => [text]));

      const expectFinished = async () => {
        await waitFor(() => {
          expect(
            ["raw", "cache", "output"].map((kind) =>
              squash(screen.getByTestId(`run-pane-tokens-${kind}`).textContent)
            )
          ).toEqual(usage);
        });
        expect(rows()).toEqual(messages);
        expect(occurrences(WHOLE)).toBe(1);
      };
      source.finish();
      await expectFinished();

      view.unmount();
      openPane();
      await expectFinished();
    }
  );

  it.each([
    {
      name: "a command between messages",
      fixture: execute,
      expected: ["execute-info", "sh", "execute-done"],
    },
    {
      name: "equal messages",
      fixture: equalMessages,
      expected: ["same-rhai-message", "same-rhai-message"],
    },
  ])(
    "shows $name in order, live and after reopening",
    async ({ fixture, expected }) => {
      const source = replay(fixture, "execute");
      const view = openPane();
      await source.start();
      for (const log of source.logs) source.deliver(log);
      expect(rows()).toEqual(expected);

      source.finish();
      view.unmount();
      openPane();
      await waitFor(() => {
        expect(rows()).toEqual(expected);
      });
    }
  );
});
