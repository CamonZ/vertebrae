import { required } from "../../../test/required";
import { beforeEach, describe, it, expect, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { GateField, StepExecution, TaskRun } from "../../../bindings";
import { HumanInputGate } from "./HumanInputGate";
import { queryClient } from "../../../query";
import type { HumanInputGateContext } from "../../../utils/humanInputGate";

const resolveGateInChat = vi.hoisted(() => vi.fn());
vi.mock("../../../hooks/useGateChat", () => ({ useResolveGateInChat: () => resolveGateInChat }));

const draftCommands = vi.hoisted(() => ({
  getHumanInputDraft: vi.fn(), setHumanInputDraft: vi.fn(), submitHumanInputDraft: vi.fn(),
}));
const gateFields = vi.hoisted(() => ({ value: [] as GateField[] }));
vi.mock("../../../hooks/useGateFields", () => ({ useGateFields: () => gateFields.value }));
vi.mock("../../../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../../bindings")>();
  return { ...actual, commands: { ...actual.commands, ...draftCommands } };
});

const RUN: TaskRun = {
  id: "run-abc-123", task_id: "task-1", project_id: "project-1", user_id: null, status: "waiting",
  max_concurrency: null, started_at: "2026-05-08T10:00:00Z", ended_at: null, stop_requested_at: null,
  latest_step_execution_id: "exec-xyz-456", outcome_kind: null, outcome_context: null,
  parent_task_run_id: null, root_task_run_id: null, triggered_by_step_execution_id: null,
  inserted_at: null, updated_at: null,
};
const EXEC: StepExecution = {
  id: "exec-xyz-456", task_id: "task-1", task_run_id: "run-abc-123", workflow_id: "wf-1",
  step_id: "approval-id", step_name: "approval", started_at: "2026-05-08T10:00:00Z", completed_at: null, status: "in_progress",
  config: null, output: null, context: null, transition_result: null, model_used: null,
  model_provider: null, token_usage: null, cost_usd: null, duration_ms: null, handoff: null, session_id: null,
};

function makeContext(overrides: Partial<HumanInputGateContext> & { fields?: GateField[] } = {}): HumanInputGateContext {
  gateFields.value = overrides.fields ?? [];
  return {
    run: "run" in overrides ? (overrides.run as TaskRun) : RUN,
    execution: "execution" in overrides ? (overrides.execution as StepExecution | null) : EXEC,
    stepName: "stepName" in overrides ? (overrides.stepName as string | null) : EXEC.step_name,
    role: "role" in overrides ? (overrides.role as string | null) : null,
    question: "question" in overrides ? (overrides.question as string | null) : "**Approve** the change?",
    outputSchema: "outputSchema" in overrides ? overrides.outputSchema : null,
    artifact: "artifact" in overrides ? (overrides.artifact as string | null) : null,
  };
}

const FIELDS: GateField[] = [
  { name: "approved", required: true, type: "boolean", question: "Ship it?", value_type: "boolean", choices: null, multiple: false, format: null },
  { name: "reason", required: true, type: "string", question: "Why?", value_type: "string", choices: null, multiple: false, format: null },
];

describe("HumanInputGate", () => {
  it("renders metadata, Stop button states, and excludes direct approve/bypass actions", async () => {
    const user = userEvent.setup();
    const onStop = vi.fn();
    const { rerender } = render(<HumanInputGate context={makeContext()} stoppable={false} />);
    expect(screen.getByTestId("human-input-gate")).toHaveAttribute("data-run-id", "run-abc-123");
    expect(screen.getByTestId("human-input-gate-execution-id")).toHaveTextContent("exec-xyz-456");
    expect(screen.getByTestId("human-input-gate-step")).toHaveTextContent("approval");
    expect(screen.queryByTestId("human-input-gate-stop")).not.toBeInTheDocument();

    rerender(<HumanInputGate context={makeContext()} stoppable={true} />);
    expect(screen.queryByTestId("human-input-gate-stop")).not.toBeInTheDocument();

    rerender(<HumanInputGate context={makeContext()} stoppable onStop={onStop} />);
    for (const forbidden of [/approve/i, /submit/i, /resume/i, /bypass/i]) expect(screen.queryByRole("button", { name: forbidden })).toBeNull();
    expect(screen.getAllByRole("button", { name: /copy full .* ID/i })).toHaveLength(2);
    await user.click(screen.getByTestId("human-input-gate-stop"));
    expect(onStop).toHaveBeenCalledTimes(1);

    rerender(<HumanInputGate context={makeContext({ execution: null, stepName: null })} stoppable isStopping onStop={onStop} />);
    expect(screen.getByTestId("human-input-gate-stop")).toBeDisabled();
    expect(screen.getByTestId("human-input-gate-stop")).toHaveTextContent("Stopping...");
    expect(screen.getByTestId("human-input-gate-execution-id")).toHaveTextContent("—");
  });

  it("expands question, role, fields, schema JSON and wires Resolve based on artifact", async () => {
    const user = userEvent.setup();
    const ctx = makeContext({
      artifact: "approval", role: "You are a release manager.",
      outputSchema: { type: "object", properties: { decision: { type: "string" } } },
      fields: [
        { ...required(FIELDS[0]), question: "Should v2 ship?" },
        { ...required(FIELDS[1]), name: "notes", required: false, question: null },
      ],
    });
    const { rerender } = render(<HumanInputGate context={ctx} />);
    await user.click(screen.getByTestId("human-input-gate-question-toggle"));
    expect(screen.getByTestId("human-input-gate-question")).toBeInTheDocument();
    await user.click(screen.getByTestId("human-input-gate-role-toggle"));
    expect(screen.getByTestId("human-input-gate-role")).toHaveTextContent("You are a release manager.");
    await user.click(screen.getByTestId("human-input-gate-fields-toggle"));
    const fields = screen.getAllByTestId("human-input-gate-field");
    expect(fields[0]).toHaveTextContent("approved (required, boolean): Should v2 ship?");
    expect(fields[1]).toHaveTextContent("notes (optional, string)");
    await user.click(screen.getByTestId("human-input-gate-schema-toggle"));
    expect(screen.getByTestId("human-input-gate-schema").textContent).toContain('"decision"');

    await user.click(screen.getByTestId("human-input-gate-resolve"));
    expect(resolveGateInChat).toHaveBeenCalledWith(ctx);

    rerender(<HumanInputGate context={makeContext({ artifact: null })} />);
    expect(screen.getByTestId("human-input-gate-resolve")).toBeDisabled();
  });

  describe("answering directly", () => {
    const draft = { execution_id: required(EXEC.id), values: {}, missing: ["approved", "reason"], invalid: [], complete: false };
    beforeEach(() => {
      queryClient.clear(); vi.clearAllMocks();
      draftCommands.getHumanInputDraft.mockResolvedValue({ status: "ok", data: null });
      draftCommands.setHumanInputDraft.mockResolvedValue({ status: "ok", data: { ...draft, complete: true, missing: [] } });
      draftCommands.submitHumanInputDraft.mockResolvedValue({ status: "ok", data: { ...draft, complete: true, missing: [] } });
    });

    it("omits direct answer when not draftable and preserves dirty edits across realtime draft updates", async () => {
      const user = userEvent.setup();
      const ctx = makeContext({ artifact: "approval", fields: FIELDS });
      const { unmount } = render(<HumanInputGate context={ctx} />);
      await waitFor(() => { expect(draftCommands.getHumanInputDraft).toHaveBeenCalledWith(EXEC.id); });
      expect(screen.queryByTestId("human-input-gate-answer-directly")).not.toBeInTheDocument();
      unmount(); queryClient.clear();
      draftCommands.getHumanInputDraft.mockResolvedValue({ status: "ok", data: draft });
      const { rerender } = render(<HumanInputGate context={ctx} />);
      await user.click(await screen.findByTestId("human-input-gate-answer-directly"));
      await user.type(screen.getByRole("textbox"), "Still typing");
      draftCommands.getHumanInputDraft.mockResolvedValue({ status: "ok", data: { ...draft, values: { approved: true, reason: "Agent" } } });
      rerender(<HumanInputGate context={{ ...ctx, execution: { ...EXEC, draft: { execution_id: EXEC.id ?? "", complete: false, updated_at: "2026-10-20T12:00:00Z" } } }} />);
      await waitFor(() => expect(screen.getByRole("radio", { name: "Yes" })).toHaveAttribute("aria-checked", "true"));
      expect(screen.getByRole("textbox")).toHaveValue("Still typing");
    });

    it("submits completed draft in order and surfaces submission errors without closing", async () => {
      const user = userEvent.setup();
      draftCommands.getHumanInputDraft.mockResolvedValue({ status: "ok", data: draft });
      const { unmount } = render(<HumanInputGate context={makeContext({ artifact: "approval", fields: FIELDS })} />);
      await user.click(await screen.findByTestId("human-input-gate-answer-directly"));
      const submit = screen.getByTestId("human-input-gate-answer-form-submit");
      expect(submit).toBeDisabled();
      await user.click(screen.getByRole("radio", { name: "Yes" })); expect(submit).toBeDisabled();
      await user.type(screen.getByRole("textbox"), "Tested"); expect(submit).toBeEnabled();
      await user.click(submit);
      await waitFor(() => { expect(draftCommands.submitHumanInputDraft).toHaveBeenCalledWith(EXEC.id); });
      expect(draftCommands.setHumanInputDraft).toHaveBeenCalledWith(EXEC.id, { approved: true, reason: "Tested" });
      expect(draftCommands.setHumanInputDraft.mock.invocationCallOrder[0]).toBeLessThan(required(draftCommands.submitHumanInputDraft.mock.invocationCallOrder[0]));
      expect(screen.queryByTestId("human-input-gate-direct-answer")).not.toBeInTheDocument();
      unmount(); queryClient.clear();
      draftCommands.getHumanInputDraft.mockResolvedValue({ status: "ok", data: { ...draft, values: { approved: false, reason: "No" }, missing: [] } });
      draftCommands.submitHumanInputDraft.mockResolvedValue({ status: "error", error: { message: "draft is missing required fields: reason" } });
      render(<HumanInputGate context={makeContext({ artifact: "approval", fields: FIELDS })} />);
      await user.click(await screen.findByTestId("human-input-gate-answer-directly"));
      await user.click(screen.getByTestId("human-input-gate-answer-form-submit"));
      expect(await screen.findByTestId("human-input-gate-answer-form-error")).toHaveTextContent("draft is missing required fields: reason");
      expect(screen.getByTestId("human-input-gate-direct-answer")).toBeInTheDocument();
    });
  });

  it("keeps Resolve last when Stop and Answer directly arrive after it", async () => {
    const actions = () =>
      [...required(screen.getByTestId("human-input-gate-resolve").parentElement).children].map((button) => button.getAttribute("data-testid"));
    queryClient.clear();
    draftCommands.getHumanInputDraft.mockResolvedValue({
      status: "ok",
      data: { execution_id: EXEC.id, values: {}, missing: [], invalid: [], complete: false },
    });
    const context = makeContext({ artifact: "approval", fields: FIELDS });
    const { rerender } = render(<HumanInputGate context={context} onStop={vi.fn()} />);
    expect(actions()).toEqual(["human-input-gate-resolve"]);

    rerender(<HumanInputGate context={context} stoppable onStop={vi.fn()} />);
    await screen.findByTestId("human-input-gate-answer-directly");
    expect(actions()).toEqual(["human-input-gate-stop", "human-input-gate-answer-directly", "human-input-gate-resolve"]);
  });

  it("shows that the gate chat is opening until it has opened", async () => {
    const user = userEvent.setup();
    let opened!: () => void;
    const onResolve = vi.fn(() => new Promise<void>((resolve) => { opened = resolve; }));
    render(<HumanInputGate context={makeContext({ artifact: "approval" })} onResolve={onResolve} />);

    const button = screen.getByTestId("human-input-gate-resolve");
    await user.click(button);
    expect(button).toBeDisabled();
    expect(button).toHaveTextContent("Opening…");

    opened();
    await waitFor(() => { expect(button).toBeEnabled(); });
    expect(onResolve).toHaveBeenCalledTimes(1);
  });
});
