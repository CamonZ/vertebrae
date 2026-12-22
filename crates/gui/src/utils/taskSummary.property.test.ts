import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { describe, expect, test } from "vitest";
import type { TaskRunStatus } from "../bindings";
import { createMockStepExecution, createMockTask, createMockTaskRun } from "../test/test-utils";
import type { ChatAttentionState } from "./chatAttention";
import type { TaskLocation } from "./taskLocation";
import {
  attentionSections,
  changedSince,
  needText,
  questionInOneLine,
  summarizeTask,
  summaryText,
  whereText,
  type AttentionSection,
  type TaskChat,
  type TaskEvidence,
} from "./taskSummary";

const NOW = Date.parse("2026-12-22T12:00:00Z");
const minutesAgo = (minutes: number) => new Date(NOW - minutes * 60_000).toISOString();

const RUN_STATUSES: TaskRunStatus[] = ["queued", "executing", "waiting", "stopping", "stopped", "completed", "failed"];
const CHAT_STATES: ChatAttentionState[] = ["blocked", "error", "needs-you", "your-turn", "running", "idle", "closed"];
const STEP_TYPES = ["human_input", "wait_children"] as const;
const STEP_NAMES = ["done", "failed", "blocked", "write_tests", "human_review", "todo"];

const LOCATION: TaskLocation = {
  status: "assigned",
  workflowId: "workflow",
  workflowName: "Build",
  stepId: "step",
  stepName: "write_tests",
  stepType: "execute",
};

const minutes = gs.integers({ minValue: 0, maxValue: 5000 });

function drawChat(tc: hegel.TestCase, index: number): TaskChat {
  const state = tc.draw(gs.sampledFrom(CHAT_STATES));
  const asks = state !== "running" && state !== "idle" && state !== "closed";

  return {
    sessionId: `chat-${String(index)}`,
    attention: { state, reason: null, since: asks ? minutesAgo(tc.draw(minutes)) : null },
    hasOwnWorktree: tc.draw(gs.booleans()),
  };
}

function drawEvidence(tc: hegel.TestCase, id = "task"): TaskEvidence {
  const status = tc.draw(gs.sampledFrom([null, ...RUN_STATUSES]));
  const time = minutesAgo(tc.draw(minutes));
  const stepName = tc.draw(gs.sampledFrom(STEP_NAMES));
  const chats = Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 3 })) }, (_, i) => drawChat(tc, i));

  return {
    chats,
    task: createMockTask({ id, completed_at: tc.draw(gs.booleans()) ? time : null }),
    location: { ...LOCATION, stepName },
    run: status && createMockTaskRun({ id: "run", task_id: id, status, started_at: time, inserted_at: time, ended_at: time, latest_step_execution_id: "exec" }),
    execution: createMockStepExecution({
      id: "exec",
      task_run_id: "run",
      step_name: stepName,
      step_type: tc.draw(gs.sampledFrom(STEP_TYPES)),
      started_at: time,
    }),
    children: [],
  };
}

const RUN_ORACLE: Record<TaskRunStatus, ChatAttentionState> = {
  queued: "running",
  executing: "running",
  stopping: "running",
  waiting: "needs-you",
  failed: "error",
  stopped: "idle",
  completed: "idle",
};

function oracleRunState({ run, execution, task }: TaskEvidence): ChatAttentionState {
  if (!run) return "idle";
  if (run.status === "waiting" && execution?.step_type === "wait_children") return "running";
  if (run.status === "failed" && task.completed_at) return "idle";
  return RUN_ORACLE[run.status];
}

const ORACLE_ORDER = "blocked error needs-you your-turn running".split(" ");

function oracleState(evidence: TaskEvidence): string {
  const present = new Set<string>([oracleRunState(evidence), ...evidence.chats.map((chat) => chat.attention.state)]);
  return ORACLE_ORDER.find((state) => present.has(state)) ?? "idle";
}

describe("summarizeTask", () => {
  test("a task takes the most urgent state among its run and its chats", () => {
    hegel.test((tc) => {
      const evidence = drawEvidence(tc);

      expect(summarizeTask(evidence).state).toBe(oracleState(evidence));
    }, { testCases: 500 });
  });

  test("every state that waits on the user carries a reason and an action, and no other state does", () => {
    hegel.test((tc) => {
      const summary = summarizeTask(drawEvidence(tc));
      const asks = ["blocked", "error", "needs-you", "your-turn"].includes(summary.state);

      expect(summary.need !== null).toBe(asks);
      expect(needText(summary, NOW) !== null).toBe(asks);
    }, { testCases: 500 });
  });

  test("renaming a step changes words only", () => {
    hegel.test((tc) => {
      const evidence = drawEvidence(tc);
      const stepName = tc.draw(gs.sampledFrom(STEP_NAMES));
      const renamed: TaskEvidence = {
        ...evidence,
        location: { ...evidence.location, stepName },
        execution: evidence.execution && { ...evidence.execution, step_name: stepName },
      };

      const [before, after] = [summarizeTask(evidence), summarizeTask(renamed)];
      expect([after.state, after.runStatus, after.need?.action]).toEqual([before.state, before.runStatus, before.need?.action]);
    }, { testCases: 300 });
  });

  test("the line is the need followed by the place, on one line", () => {
    hegel.test((tc) => {
      const summary = summarizeTask(drawEvidence(tc));
      const text = summaryText(summary, NOW);
      const parts = [needText(summary, NOW), whereText(summary, NOW)].filter(Boolean);

      expect(text).toBe(parts.join(" · "));
      expect(text).not.toContain("\n");
    }, { testCases: 300 });
  });
});

describe("summary wording", () => {
  const base = (overrides: Partial<TaskEvidence>): TaskEvidence => ({
    task: createMockTask({ id: "task" }),
    location: LOCATION,
    run: null,
    execution: null,
    chats: [],
    children: [],
    ...overrides,
  });
  const textOf = (overrides: Partial<TaskEvidence>) => summaryText(summarizeTask(base(overrides)), NOW);

  test("a gate shows its question", () => {
    const run = createMockTaskRun({ id: "run", status: "waiting", latest_step_execution_id: "exec" });
    const execution = createMockStepExecution({
      id: "exec",
      step_type: "human_input",
      started_at: minutesAgo(14),
      config: { question: "## Context\nThe **schema** changed.\nShip it?", output_schema: {} },
    });

    expect(textOf({ run, execution })).toBe("Needs you: Ship it? · 14m · Build › Write tests");
  });

  test("exhausted retries name the step and the attempts", () => {
    const run = createMockTaskRun({
      status: "failed",
      ended_at: minutesAgo(120),
      outcome_kind: "retry_exhausted",
      outcome_context: { current_attempt: 3, max_attempts: 3 },
    });

    expect(textOf({ run, execution: createMockStepExecution({ step_name: "write_tests" }) })).toBe(
      "Error: Write tests failed after 3 attempts · 2h · Build › Write tests"
    );
  });

  test("dependencies, running time and child progress follow the place", () => {
    const run = createMockTaskRun({ status: "executing", started_at: minutesAgo(12) });
    const children = [
      createMockTask({ level: "ticket", completed_at: minutesAgo(1) }),
      createMockTask({ level: "ticket" }),
    ];

    expect(textOf({ run, children })).toBe("Build › Write tests · running 12m · 1 of 2 tickets done");
  });

  test("a task held by its dependencies says so without asking for the user", () => {
    const controls = { runnable: false, stoppable: false, disabled_reason_code: "blocked" as const, disabled_reason: null, active_run: null };

    expect(textOf({ task: createMockTask({ run_controls: controls }) })).toBe("Build › Write tests · blocked by other tasks");
  });

  test("a question is picked out of markdown", () => {
    hegel.test((tc) => {
      const word = () => tc.draw(gs.sampledFrom(["alpha", "beta", "gamma"]));
      const [heading, body, ask] = [word(), word(), `${word()} ${word()}?`];

      expect(questionInOneLine(`# ${heading}\n\n- ${body}\n\n**${ask}**`)).toBe(ask);
      expect(questionInOneLine(`# ${heading}\n\n${body}`)).toBe(heading);
    }, { testCases: 60 });
  });
});

const SECTION_ORACLE: Partial<Record<ChatAttentionState, string>> = {
  blocked: "needs-you",
  error: "needs-you",
  "needs-you": "needs-you",
  "your-turn": "your-turn",
  running: "running",
};

const drawSummaries = (tc: hegel.TestCase) =>
  Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 12 })) }, (_, i) =>
    summarizeTask(drawEvidence(tc, `task-${String(i)}`))
  );

describe("attentionSections", () => {
  test("each task sits in the one section its state names, whatever the input order", () => {
    hegel.test((tc) => {
      const summaries = drawSummaries(tc);
      const sections = attentionSections(summaries);

      for (const { key, taskIds } of sections) {
        const expected = summaries.filter(({ state }) => SECTION_ORACLE[state] === key).map(({ taskId }) => taskId);
        expect([...taskIds].sort()).toEqual(expected.sort());
      }
      expect(attentionSections([...summaries].reverse())).toEqual(sections);
    }, { testCases: 300 });
  });

  test("a section goes from most to least urgent, and from longest to shortest wait", () => {
    hegel.test((tc) => {
      const summaries = new Map(drawSummaries(tc).map((summary) => [summary.taskId, summary]));

      for (const { taskIds } of attentionSections(summaries.values())) {
        const keys = taskIds.map((id) => {
          const summary = summaries.get(id);
          const since = summary?.need?.since ?? summary?.run?.since;
          return [ORACLE_ORDER.indexOf(summary?.state ?? ""), since ? Date.parse(since) : Infinity] as const;
        });
        const sorted = [...keys].sort(([a, x], [b, y]) => a - b || (x === y ? 0 : x - y));

        expect(keys).toEqual(sorted);
      }
    }, { testCases: 300 });
  });

  test("changes count tasks that arrived, left or moved section", () => {
    hegel.test((tc) => {
      const [shown, current] = [attentionSections(drawSummaries(tc)), attentionSections(drawSummaries(tc))];
      const keyOf = (sections: readonly AttentionSection[], id: string) => sections.find(({ taskIds }) => taskIds.includes(id))?.key;
      const ids = [...new Set([...shown, ...current].flatMap(({ taskIds }) => taskIds))];
      const moved = ids.filter((id) => keyOf(current, id) !== keyOf(shown, id));

      expect(changedSince(shown, current)).toBe(moved.length);
      expect(changedSince(current, current)).toBe(0);
    }, { testCases: 300 });
  });
});
