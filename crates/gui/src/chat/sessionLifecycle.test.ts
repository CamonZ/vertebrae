import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { describe, expect, it, vi } from "vitest";
import { reduceSession } from "./sessionReducer";

import { chatFocusArea, saveChatFocusArea } from "../stores/uiSelectors";

import { deriveGateChatStatus, gateChatBinding } from "../utils/gateChat";
import { resolveHumanInputGate } from "../utils/humanInputGate";
import { commands, type StepExecution, type TaskRun } from "../bindings";
import { clearPersistedLocalChatSessions, loadPersistedLocalChatSession as saved } from "../query/localChatPersistence";

import { actions, at, current, failure, gate, open, question, resetRuntime, session, user } from "./chatFixture";
describe("title selection", () => {
  const candidate = { title: "Generated", confidence: 0.72, sufficientSignal: true, userMessageCount: 2 };

  it("replaces a generated title only on confident explicit regeneration", () => {
    const event = { domain: "runtime", kind: "titleCandidate", candidate, options: undefined } as const;
    const generated = reduceSession(session(open()), event);
    hegel.test((tc) => {
      const confidence = tc.draw(gs.integers({ minValue: 0, maxValue: 100 })) / 100;
      const replaceGenerated = tc.draw(gs.sampledFrom([true, false]));
      const sufficientSignal = tc.draw(gs.sampledFrom([true, false]));
      const replacement = { title: "Next", confidence, sufficientSignal, userMessageCount: 3 };
      const next = reduceSession(generated, { ...event, options: { replaceGenerated }, candidate: replacement });
      if (replaceGenerated && sufficientSignal && confidence >= 0.72)
        expect(next).toMatchObject({ title: "Next", titleUserMessageCount: 3, titleConfidence: confidence });
      else expect(next).toBe(generated);
    });
  });

  it("protects the confirmed title across stale generation, manual saves and reopen", async () => {
    const id = open();
    const check = (title: string | null, titleStatus: string, titleConfidence: number | null) => {
      for (const row of [session(id), saved(id)]) expect(row).toMatchObject({ title, titleStatus, titleConfidence });
    };
    actions.setSessionTitleCandidate(id, { ...candidate, title: null, sufficientSignal: false, confidence: 0.12 });
    check(null, "low_confidence", 0.12);
    actions.setSessionTitleCandidate(id, candidate);
    expect(await actions.setSessionManualTitle(id, " ")).toBe(false);
    check("Generated", "generated", 0.72);

    actions.addMessage(id, user("old"));
    actions.clearMessages(id);
    actions.setSessionTitleCandidate(id, candidate, { replaceGenerated: true, expectedMessageCount: 1 });
    expect(session(id)).toMatchObject({ title: null, titleStatus: "pending", messages: [] });

    expect(await actions.setSessionManualTitle(id, "  Manual   title  ")).toBe(true);
    actions.setSessionTitleCandidate(id, candidate, { replaceGenerated: true });
    check("Manual title", "manual", null);
    actions.closeSession(id);
    expect(await actions.selectPersistedSession(id)).toBe(true);
    check("Manual title", "manual", null);

    vi.spyOn(commands, "saveLocalChatSessionIndex").mockResolvedValue(failure("disk full"));
    expect(await actions.setSessionManualTitle(id, "Rejected")).toBe(false);
    check("Manual title", "manual", null);
  });
});

it("clears the transcript, draft, spawn index and persisted resume state together", () => {
  const id = open();
  const revision = () => current().spawnOutlineRevisions[id];
  actions.addMessage(id, user("go"));
  actions.addMessage(id, { kind: "tool_call", toolName: "Agent", toolId: "agent", input: "{}", timestamp: at(2) });
  expect(revision()).toBe(1);
  expect(current().spawnOutlineSignatures[id]).toContain("agent");
  actions.setBackendSessionId(id, "backend");
  actions.setProviderResumeId(id, "conv");
  expect(revision()).toBe(2);
  actions.updateLastAssistantMessage(id, "draft");
  expect(saved(id)?.providerResumeId).toBe("conv");

  actions.clearMessages(id);
  expect(revision()).toBe(3);
  expect(current().spawnOutlineSignatures[id]).not.toContain("agent");
  expect(saved(id)).toBeNull();
  const cleared = {
    messages: [],
    streamingAssistant: null,
    phase: { kind: "idle", backend: null, turn: null },
    providerResumeId: null,
  };
  expect(session(id)).toMatchObject(cleared);
  resetRuntime();
  const reopened = open();
  expect(reopened).not.toBe(id);
  expect(session(reopened)).toMatchObject(cleared);
});

it.each(["resolved", "unavailable"])("keeps a single %s structured question", (status) => {
  const id = open();
  const toolId = "ask";
  const call = { kind: "tool_call", toolName: "AskUserQuestion", toolId, input: "{}", timestamp: at(0) } as const;
  actions.addMessage(id, call);
  actions.addMessage(id, question);
  expect(session(id).messages).toMatchObject([question]);
  if (status === "resolved") {
    const result = { kind: "tool_result", toolId, result: "received", isError: false, timestamp: at(6) } as const;
    actions.addMessage(id, result);
    actions.resolveUserQuestion(id, "q");
  } else actions.markPendingUserQuestionsUnavailable(id);
  expect(session(id).messages).toMatchObject([{ ...question, status }]);
});

it.each([true, false])("forgets the view on close or reset with panel open %s", (open) => {
  const id = actions.openSession("Chat", "/repo");
  saveChatFocusArea(id, "transcript");
  actions.setPanelOpen(open);
  expect(current().panelOpen).toBe(open);
  actions.togglePanel();
  expect(current().panelOpen).toBe(!open);
  if (open) actions.closeSession(id);
  else actions.reset();
  expect(chatFocusArea(id)).toBe("composer");
});

describe("openGateSession", () => {
  it("keeps one chat and an independent attempt count per step across interleaved retries", () => {
    hegel.test((tc) => {
      resetRuntime();
      clearPersistedLocalChatSessions();

      const steps = tc.draw(gs.integers({ minValue: 2, maxValue: 5 }));
      const retries = tc.draw(gs.integers({ minValue: 1, maxValue: 8 }));
      const history: StepExecution[] = [];
      const chats = new Map<number, { id: string; count: number }>();

      for (let i = 0; i < steps + retries; i++) {
        const index = i < steps ? i : tc.draw(gs.integers({ minValue: 0, maxValue: steps - 1 }));
        const previous = chats.get(index);
        const count = (previous?.count ?? 0) + 1;
        const id = `execution-${String(i)}`;
        const run = { id: "run", status: "waiting", latest_step_execution_id: id } as TaskRun;
        const execution: StepExecution = {
          id, task_id: "task", task_run_id: run.id, workflow_id: "workflow",
          step_id: `step-${String(index)}`, step_type: "human_input", step_name: previous ? "renamed" : "approve",
          started_at: new Date(i * 1000).toISOString(), status: "in_progress",
          config: { version: 2, artifact: "approval" },
        };

        const executions = [...history, execution];
        const context = resolveHumanInputGate(run, executions);
        const binding = context && gateChatBinding(context);
        if (!binding) throw new Error("Missing waiting gate");

        const opened = actions.openGateSession(binding, "/repo");
        expect(opened.created).toBe(!previous);
        if (previous) expect(opened.sessionId).toBe(previous.id);
        expect(context.attempt).toBe(count);
        expect(deriveGateChatStatus(binding, run, executions)).toMatchObject({
          attempt: count, waitingExecutionId: id,
        });

        chats.set(index, { id: opened.sessionId, count });
        history.push({ ...execution, completed_at: new Date(i * 1000 + 500).toISOString(), status: "completed" });
      }
    });
  });

  it("keeps permissions and the linked entity through a provider change and cleared messages", () => {
    const association = { ticketId: "owner" };

    hegel.test((tc) => {
      const permissionMode = tc.draw(gs.sampledFrom(["default", "auto", "bypassPermissions"] as const));
      const harness = tc.draw(gs.sampledFrom(["codex", "acp"] as const));
      const { sessionId } = actions.openGateSession(gate, "/repo", { harness: "claude", permissionMode, association });

      actions.setSessionHarness(sessionId, harness, "other");
      actions.clearMessages(sessionId);

      expect(session(sessionId)).toMatchObject({ harness, association });
      expect(session(sessionId).permissionMode).toBe(harness === "acp" ? "default" : permissionMode);

      resetRuntime();
      clearPersistedLocalChatSessions();
    });
  });

  it.each([0, 1, 20])("adds one focused tab to %i open tabs", (count) => {
    for (let i = 0; i < count; i++) actions.startFreshSessionInNewTab("Other", "/repo");
    const before = current().paneLayout.order;
    expect(before).toHaveLength(count);
    const { sessionId, created } = actions.openGateSession(gate, "/repo");

    expect(created).toBe(true);
    expect(current()).toMatchObject({ activeSessionId: sessionId, panelOpen: true });
    const { order, activeId } = current().paneLayout;
    expect(order).toHaveLength(count + 1);
    expect(order.filter((pane) => before.includes(pane))).toEqual(before);
    expect(order.find((pane) => pane.id === activeId)?.sessionId).toBe(sessionId);
    expect(session(sessionId)).toMatchObject({ label: "Resolve approve", projectPath: "/repo", gate });
    expect(saved(sessionId)?.gate).toEqual(gate);
  });

  it.each([false, true])("reuses a step across executions with closed tab %s", (closed) => {
    const { sessionId } = actions.openGateSession(gate, "/repo");
    if (closed) actions.closeSession(sessionId);
    const other = actions.openGateSession({ ...gate, step_id: "other", execution_id: "other-exec" }, "/repo");
    expect(other.created).toBe(true);
    expect(other.sessionId).not.toBe(sessionId);

    const next = closed ? gate : { ...gate, execution_id: "exec-2" };
    expect(actions.openGateSession(next, "/repo")).toEqual({ sessionId, created: false, gateChanged: !closed });
    expect(current().activeSessionId).toBe(sessionId);
    expect(session(sessionId).gate).toEqual(next);
  });
});
