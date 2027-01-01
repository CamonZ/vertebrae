import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { RunExecution, StepEvidence, TaskRun } from "../../../bindings";
import type { HistoryRead, RunHistory } from "../../../hooks/useRunHistory";
import { projectRunHistory } from "../../../hooks/useRunHistory";
import { useUIStore } from "../../../stores/uiStore";
import { createMockTaskRun } from "../../../test/test-utils";
import type { Thread } from "../../thread/types";
import { RunSteps } from "./RunSteps";
import { toolCounts, visitTranscript, type VisitTranscript } from "./runThreads";
import { visitNames } from "./visitNames";

const mocks = vi.hoisted(() => ({
  evidence: {} as Partial<StepEvidence>,
  read: {} as object,
  runs: [] as TaskRun[],
}));
vi.mock("../../../hooks", () => ({
  useTask: (id: string) => ({ task: { title: `Title of ${id}`, key: "T-1" } }),
}));
vi.mock("../../../hooks/useTaskRuns", () => ({
  useTaskRuns: () => ({ runs: mocks.runs, error: null, refetch: vi.fn() }),
}));
vi.mock("../../../hooks/useRunHistory", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../../../hooks/useRunHistory")>()),
  useStepEvidence: () => ({
    status: "ready", staleReason: null, retry: vi.fn(),
    data: { ...NOTHING_RECORDED, ...mocks.evidence }, ...mocks.read,
  }),
}));

const NOTHING_RECORDED = {
  redacted: false,
  config: { state: "not_recorded" }, prompt: { state: "not_recorded" }, session: { state: "not_recorded" },
  native_session_id: { state: "not_recorded" }, routing: { state: "not_applicable" },
  source_revision: { state: "not_recorded" }, artifacts: { state: "not_recorded" },
};
const AT = "2027-01-01T00:00:00Z";
const conversation = {
  kind: "automated" as const, taskId: "task-1", runId: "run-1",
  scope: { connection_id: "local", project_id: "project-1" },
};

const execution = (id: string, step: string, overrides: Partial<RunExecution> = {}): RunExecution => ({
  id, task_id: "task-1", task_run_id: "run-1", workflow_id: null, step_id: `step-${step}`, step_name: step,
  step_type: "llm_inference", status: "completed", attempt: 1, retry_of_execution_id: null, model: null,
  model_provider: null, harness: null, duration_ms: 1000, inserted_at: AT, updated_at: AT, ...overrides,
});
const childOf = (trigger: string | null, overrides: Partial<TaskRun>) =>
  createMockTaskRun({ parent_task_run_id: "run-1", triggered_by_step_execution_id: trigger, ...overrides });

const LOOP = [
  execution("build-1", "build"),
  execution("review-1", "review"),
  execution("route-1", "route", { step_type: "route" }),
  execution("build-2", "build"),
];

function renderSteps({
  executions = LOOP,
  tree = [],
  run = createMockTaskRun({ id: "run-1" }),
  visitId = null,
  transcript = { status: "missing" },
  history,
}: {
  executions?: RunExecution[];
  tree?: TaskRun[];
  run?: TaskRun;
  visitId?: string | null;
  transcript?: VisitTranscript;
  history?: HistoryRead<RunHistory>;
} = {}) {
  const onGo = vi.fn();
  const onClose = vi.fn();
  render(
    <RunSteps
      id="steps"
      conversation={conversation}
      history={history ?? {
        status: "ready", staleReason: null, retry: vi.fn(), data: projectRunHistory({ run, executions }, [run, ...tree]),
      }}
      visitId={visitId}
      transcriptOf={() => transcript}
      onGo={onGo}
      onClose={onClose}
    />
  );
  return { onGo, onClose, panel: within(screen.getByTestId("run-steps")) };
}

const visitRows = () => screen.getAllByTestId("run-steps-visit").map((row) => row.textContent);
const place = (visitId: string | null) => ({ taskId: "task-1", runId: "run-1", visitId });

beforeEach(() => {
  Element.prototype.scrollIntoView = vi.fn();
  mocks.evidence = {};
  mocks.read = {};
  mocks.runs = [];
});

describe("RunSteps", () => {
  it("lists every visit in order and tells repeats of a step apart", () => {
    const { onGo } = renderSteps();

    expect(visitRows()).toEqual([
      expect.stringMatching(/^buildVisit 1 of 2/),
      expect.stringMatching(/^reviewCompleted/),
      expect.stringMatching(/^routeCompleted/),
      expect.stringMatching(/^buildVisit 2 of 2/),
    ]);
    fireEvent.click(screen.getByRole("button", { name: /^build ?Visit 2 of 2/ }));
    expect(onGo).toHaveBeenCalledWith(place("build-2"));
  });

  it("names the state of each visit, with a parked question waiting like its run", () => {
    renderSteps({
      executions: [
        execution("a", "a", { status: "failed" }),
        execution("b", "b", { status: "cancelled" }),
        execution("c", "c", { status: "in_progress" }),
        execution("d", "d", { status: "in_progress", step_type: "human_input" }),
      ],
    });

    expect(visitRows()).toEqual(["aFailed", "bStopped", "cRunning", "dWaiting"]);
  });

  it("opens parallel child runs of a visit, and the exact visit that started this run", () => {
    const { onGo } = renderSteps({
      visitId: "build-1",
      run: createMockTaskRun({ id: "run-1", parent_task_run_id: "parent", triggered_by_step_execution_id: "origin" }),
      tree: [
        createMockTaskRun({ id: "parent", task_id: "task-0" }),
        childOf("build-1", { id: "child-a", task_id: "task-a", status: "completed" }),
        childOf("build-1", { id: "child-b", task_id: "task-b", status: "failed" }),
      ],
    });
    const related = screen.getAllByTestId("run-steps-related-run");

    expect(visitRows()[0]).toMatch(/Visit 1 of 2 · 2 children/);
    related.forEach((row) => fireEvent.click(row));
    expect(onGo.mock.calls).toEqual([
      [{ taskId: "task-0", runId: "parent", visitId: "origin" }],
      [{ taskId: "task-a", runId: "child-a", visitId: null }],
      [{ taskId: "task-b", runId: "child-b", visitId: null }],
    ]);
  });

  it("explains a decision and links where it came from and went", () => {
    mocks.evidence = {
      session: { state: "not_applicable" },
      routing: {
        state: "recorded",
        value: {
          mode: "deterministic", config_version: 1, matched_rule_id: "rejected", used_default: false,
          source_execution_id: "review-1", destination: { kind: "step", step_id: "step-build" },
          context: null, session: null, handoff: null,
        },
      },
    };
    const { onGo, panel } = renderSteps({ visitId: "route-1" });

    expect(panel.getByText("Matched rule rejected")).toBeInTheDocument();
    fireEvent.click(panel.getByRole("button", { name: "build (visit 2 of 2)" }));
    fireEvent.click(panel.getByRole("button", { name: "review" }));
    expect(onGo.mock.calls).toEqual([[place("build-2")], [place("review-1")]]);
    expect(panel.queryByText("Session")).toBeNull();
  });

  it.each([
    ["New conversation", { resume_session_id: null, forked_from_execution_id: null }],
    ["Continues from build (visit 1 of 2)", { resume_session_id: "native", forked_from_execution_id: null }],
    ["Forked from review", { resume_session_id: null, forked_from_execution_id: "review-1" }],
  ])("shows where a session starts: %s", (text, session) => {
    mocks.evidence = {
      session: { state: "recorded", value: { conversation_root_execution_id: "build-1", ...session } },
    };
    const { panel } = renderSteps({ visitId: "build-2" });

    expect(panel.getByText("Session").nextElementSibling).toHaveTextContent(text);
  });

  it("shows the recorded instructions, tools and redaction, and says what was not recorded", () => {
    const thread = {
      id: "build-1",
      turns: [{ id: "t", messages: [
        { type: "tool", evt: "1", name: "Bash" }, { type: "tool", evt: "2", name: "Bash" }, { type: "tool", evt: "3", name: "Read" },
      ] }],
    } as unknown as Thread;
    mocks.evidence = { redacted: true, prompt: { state: "recorded", value: "First\nSecond" } };
    const { panel } = renderSteps({ visitId: "build-1", transcript: { status: "shown", thread } });

    expect(panel.getByText("Prompt (2 lines)")).toBeInTheDocument();
    expect(panel.getByText("Bash × 2, Read × 1")).toBeInTheDocument();
    expect(panel.getByText("Credentials are hidden.")).toBeInTheDocument();
    expect(panel.getByText("Session").nextElementSibling).toHaveTextContent("Not recorded");
  });

  it("keeps showing what it has when a refresh fails, and offers a retry when nothing loaded", () => {
    const retry = vi.fn();
    mocks.read = { staleReason: "offline", retry };
    const stale = renderSteps({ visitId: "build-1" });
    expect(stale.panel.getByText(/may be out of date: offline/)).toBeInTheDocument();
    expect(stale.panel.getByText("Session")).toBeInTheDocument();
    cleanup();

    const failed = renderSteps({ history: { status: "failed", message: "no route", retry } });
    expect(failed.panel.getByRole("alert")).toHaveTextContent("Could not load the steps of this run: no route");
    fireEvent.click(failed.panel.getByRole("button", { name: "Retry" }));
    expect(retry).toHaveBeenCalledOnce();
  });

  it("chooses another run of the task, and closes on Escape", () => {
    mocks.runs = [createMockTaskRun({ id: "run-1" }), createMockTaskRun({ id: "run-0", status: "failed" })];
    const { onGo, onClose, panel } = renderSteps();

    fireEvent.click(panel.getByTestId("run-steps-runs"));
    fireEvent.click(screen.getByRole("menuitemcheckbox", { name: /^run-0 · Failed/ }));
    expect(onGo).toHaveBeenCalledWith({ taskId: "task-1", runId: "run-0", visitId: null });

    fireEvent.keyDown(screen.getByTestId("run-steps"), { key: "Escape" });
    expect(onClose).toHaveBeenCalledOnce();
  });
});

describe("visitNames", () => {
  it("numbers generated loops and retries so that no two visits share a name", () => {
    hegel.test((tc) => {
      // Each entry is one visit to a step, with how often it was retried.
      const visits = tc.draw(gs.arrays(gs.tuples(
        gs.sampledFrom(["build", "review", "test"]), gs.integers({ minValue: 0, maxValue: 2 })
      ), { maxSize: 8 }));
      const executions = visits.flatMap(([step, retries], visit) =>
        Array.from({ length: retries + 1 }, (_, retry) =>
          execution(`${String(visit)}/${String(retry)}`, step, { attempt: retry + 1 }))
      );
      const names = visitNames(executions);

      visits.forEach(([step, retries], index) => {
        const total = visits.filter(([other]) => other === step).length;
        const nth = visits.slice(0, index + 1).filter(([other]) => other === step).length;
        for (let retry = 0; retry <= retries; retry += 1) {
          const parts = [
            ...(total > 1 ? [`Visit ${String(nth)} of ${String(total)}`] : []),
            ...(retry > 0 ? [`Retry ${String(retry)}`] : []),
          ];
          expect(names.get(`${String(index)}/${String(retry)}`)).toEqual({ step, repeat: parts.join(" · ") || null });
        }
      });
    }, { testCases: 300 });
  });
});

describe("visitTranscript", () => {
  const thread = (id: string) => ({ id, turns: [] }) as unknown as Thread;
  const ids = ["a", "b", "c", "d"];

  it("waits for the start of the oldest loaded visit, and only calls a passed visit missing", () => {
    const loaded = [thread("b"), thread("d")];
    const statuses = (hasOlder: boolean) => ids.map((id) => visitTranscript(id, ids, loaded, hasOlder).status);

    expect(statuses(true)).toEqual(["loading", "loading", "missing", "shown"]);
    expect(statuses(false)).toEqual(["missing", "shown", "missing", "shown"]);
  });

  it("counts the tools of subagents with those of their step", () => {
    const inner = { id: "s", turns: [{ id: "t", messages: [{ type: "tool", evt: "1", name: "Read" }] }] };
    const outer = { id: "a", turns: [{ id: "t", messages: [{ type: "spawn", evt: "2", thread: inner }, { type: "tool", evt: "3", name: "Read" }] }] };

    expect([...toolCounts(outer as unknown as Thread)]).toEqual([["Read", 2]]);
  });

  it("opens the artifact version a step without a transcript wrote", async () => {
    mocks.evidence = {
      artifacts: {
        state: "recorded",
        value: [{ artifact_id: "report", revision: 2, filename: "report.md", written_at: AT }],
      },
    };
    const { panel } = renderSteps({ visitId: "build-2" });

    await userEvent.click(panel.getByRole("button", { name: "Wrote 1 artifact" }));
    await userEvent.click(screen.getByRole("menuitem", { name: "report.md · version 2" }));

    expect(useUIStore.getState().project.artifact).toMatchObject({
      kind: "version",
      id: "report",
      source: { kind: "execution", runId: "run-1", executionId: "build-2", revision: 2 },
    });
  });

  it("reports missing artifacts only once the step has finished", () => {
    renderSteps({ executions: [execution("build-1", "build")], visitId: "build-1" });
    expect(screen.getByText("Artifacts").nextElementSibling).toHaveTextContent("Not recorded");

    cleanup();
    renderSteps({ executions: [execution("build-1", "build", { status: "in_progress" })], visitId: "build-1" });
    expect(screen.queryByText("Artifacts")).not.toBeInTheDocument();
  });
});
