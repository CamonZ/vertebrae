import { describe, expect, it } from "vitest";
import type { StepExecution, TaskRun } from "../bindings";
import {
  GATE_CHAT_KICKOFF,
  deriveGateChatStatus,
  gateChatAcceptsSubmission,
  gateChatBinding,
  gateChatLabel,
  hiddenTurn,
  isHiddenTurn,
  isSameGate,
  parseGateDraftCommand,
  parseGateDraftSubmission,
  parseGateResolutionSubmission,
} from "./gateChat";
import type { HumanInputGateContext } from "./humanInputGate";

const ctx = (overrides: Partial<HumanInputGateContext> = {}): HumanInputGateContext => ({
  run: { id: "run-1" } as TaskRun,
  execution: { step_id: "approval-id", id: "exec-1" } as StepExecution,
  stepName: "approve",
  role: "Release manager",
  question: "Ship v2?",
  outputSchema: { type: "object" },
  artifact: "approval",
  attempt: 1,
  ...overrides,
});

describe("gateChat", () => {
  it("parses draft commands and rejects malformed commands", () => {
    expect(parseGateDraftCommand(`vtb gate set exec-1 --values '{"approved":true,"note":"it'\\''s fine"}'`)).toEqual({
      action: "set", executionId: "exec-1", values: { approved: true, note: "it's fine" },
    });
    expect(parseGateDraftCommand("vtb --json gate show exec-1")).toEqual({ action: "show", executionId: "exec-1" });
    expect(parseGateDraftCommand(`bash -lc "vtb gate submit exec-1"`)).toEqual({ action: "submit", executionId: "exec-1" });
    for (const bad of ["vtb artifact add a.json", "vtb gate set exec-1", "vtb gate set exec-1 --values '[1]'", "vtb gate submit exec-1 --values '{}'", "vtb gate show", "vtb gate delete exec-1"]) {
      expect(parseGateDraftCommand(bad)).toBeNull();
    }
  });

  it("binds gates, revisions, identity helpers, and submission parsers", () => {
    const gate = gateChatBinding(ctx());
    expect(gate).toEqual({
      task_run_id: "run-1", step_id: "approval-id", step_name: "approve", execution_id: "exec-1", artifact: "approval",
      role: "Release manager", question: "Ship v2?", output_schema: { type: "object" }, revision: null,
    });
    expect(gateChatBinding(ctx({ question: null, outputSchema: null }))).toMatchObject({ question: null, output_schema: null });
    expect(gateChatBinding(ctx({ attempt: 2, execution: { step_id: "approval-id", id: "exec-2", handoff: '{"reasons":"missing"}' } as StepExecution }))).toMatchObject({
      execution_id: "exec-2", revision: { attempt: 2, verdict: { reasons: "missing" } },
    });
    expect(gateChatBinding(ctx({ attempt: 2, execution: { step_id: "approval-id", id: "exec-2", handoff: "raw" } as StepExecution }))).toMatchObject({ revision: { attempt: 2, verdict: "raw" } });
    expect(gateChatBinding(ctx({ attempt: 2, execution: { step_id: "approval-id", id: "exec-2" } as StepExecution }))).toMatchObject({ revision: { attempt: 2, verdict: null } });
    for (const bad of [{ execution: { id: "legacy" } as StepExecution }, { artifact: null }, { artifact: "  " }, { execution: null }, { execution: { id: null } as StepExecution }, { stepName: null }]) {
      expect(gateChatBinding(ctx(bad))).toBeNull();
    }

    if (!gate) throw new Error("expected binding");
    expect(isSameGate(gate, { ...gate, task_run_id: "run-1" })).toBe(true);
    expect(isSameGate(gate, { ...gate, step_name: "review" })).toBe(true);
    expect(isSameGate(gate, { ...gate, task_run_id: "run-2" })).toBe(false);
    expect(isHiddenTurn(GATE_CHAT_KICKOFF)).toBe(true);
    expect(isHiddenTurn(`  ${hiddenTurn("v")}`)).toBe(true);
    expect(isHiddenTurn("Ship it")).toBe(false);
    expect(gateChatLabel("approve")).toBe("Resolve approve");

    const cmd = "vtb artifact add approval.json --subject-type step_execution --subject-id exec-2 --logical-name approval --body '{\"answer\":\"don'\\''t ship\"}'";
    expect(parseGateResolutionSubmission(cmd, gate)).toEqual({ artifact: "approval", executionId: "exec-2", values: { answer: "don't ship" } });
    expect(parseGateResolutionSubmission(cmd.replace("approval.json", "other.json"), gate)).toBeNull();

    const snap = { execution_id: "exec-1", complete: true, values: { approved: false } };
    expect(parseGateDraftSubmission(JSON.stringify(snap), "exec-1", "approval")).toEqual({ executionId: "exec-1", artifact: "approval", values: snap.values });
    for (const bad of ["Submitted", "{}", JSON.stringify({ ...snap, complete: false }), JSON.stringify({ ...snap, execution_id: "other" })]) {
      expect(parseGateDraftSubmission(bad, "exec-1", "approval")).toBeNull();
    }
  });

  it("derives gate chat status across all phases and terminal runs", () => {
    const gate = { task_run_id: "run-1", step_id: "approval-id", step_name: "approve" };
    const at = (s: number) => new Date(Date.UTC(2026, 9, 18, 12, 0, s)).toISOString();
    const run = (status: TaskRun["status"]) => ({ id: "run-1", status }) as TaskRun;
    const exec = (id: string, step_name: string, step_type: string, start: number, end: number | null = null): StepExecution => ({
      id, task_id: "t", task_run_id: "run-1", workflow_id: "w", step_id: step_type === "human_input" ? "approval-id" : id, step_name, step_type,
      started_at: at(start), completed_at: end === null ? null : at(end), status: end === null ? "in_progress" : "completed",
    });

    const first = exec("gate-1", "approve", "human_input", 0);
    const submitted = exec("gate-1", "approve", "human_input", 0, 5);
    const evaluated = exec("eval-1", "review", "structured_inference", 6, 8);
    const routed = exec("route-1", "decide", "route", 9, 10);

    expect(deriveGateChatStatus(gate, run("waiting"), [{ ...first, draft: { execution_id: "gate-1", complete: false, updated_at: at(3) } }])).toEqual({
      phase: "drafting", attempt: 1, waitingExecutionId: "gate-1", waitingSince: at(0), draftUpdatedAt: at(3),
    });
    expect(deriveGateChatStatus(gate, run("executing"), [submitted, evaluated, routed, exec("route-2", "again", "route", 11)])).toMatchObject({ phase: "under_review" });
    const other = { ...first, id: "same-label", step_id: "other", started_at: at(11) };
    expect(deriveGateChatStatus(gate, run("waiting"), [submitted, routed, other])).toMatchObject({
      phase: "accepted", attempt: 1,
    });

    const rejected = deriveGateChatStatus(gate, run("waiting"), [exec("gate-2", "approve", "human_input", 11), submitted, evaluated, routed]);
    expect(rejected).toMatchObject({ phase: "rejected", attempt: 2, waitingExecutionId: "gate-2" });
    expect(gateChatAcceptsSubmission(rejected)).toBe(true);
    expect(deriveGateChatStatus(gate, run("executing"), [submitted, evaluated, routed, exec("ship-1", "ship", "llm_inference", 11)])).toMatchObject({ phase: "accepted" });

    for (const status of ["stopping", "stopped", "failed", "completed"] as const) {
      const closed = deriveGateChatStatus(gate, run(status), [first]);
      expect(closed).toMatchObject({ phase: "closed", waitingExecutionId: null });
      expect(gateChatAcceptsSubmission(closed)).toBe(false);
    }
    expect(deriveGateChatStatus(gate, { id: "run-2", status: "waiting" } as TaskRun, [first])).toBeNull();
    expect(deriveGateChatStatus(gate, run("executing"), [evaluated])).toBeNull();
    expect(gateChatAcceptsSubmission(null)).toBe(true);
  });
});
