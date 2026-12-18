import { required } from "../../test/required";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { GateDraft, GateField, LocalChatGateBinding } from "../../bindings";
import { useChatStore, type ChatMessage, type ChatSession } from "../../stores/chatStore";
import { usePreferencesStore } from "../../stores/preferencesStore";
import type { GateChatStatus } from "../../utils/gateChat";
import { DEFAULT_GATE_STEERING_THRESHOLDS } from "../../utils/gateDraft";
import { GateDraftProgress } from "./GateDraftProgress";
import { GateSteering } from "./GateSteering";

const sendGateHiddenTurn = vi.hoisted(() => vi.fn().mockResolvedValue(true));
const setGateDraft = vi.hoisted(() => vi.fn());
const stopRun = vi.hoisted(() => vi.fn().mockResolvedValue({ status: "ok", data: null }));
const gateFields = vi.hoisted(() => ({ value: [] as GateField[] }));

vi.mock("../../hooks/useGateChat", () => ({ sendGateHiddenTurn }));
vi.mock("../../hooks/useHumanInputDraft", () => ({ setGateDraft }));
vi.mock("../../bindings", () => ({ commands: { stopRun } }));
vi.mock("../../hooks/useGateFields", () => ({ useGateFields: () => gateFields.value }));

const FIELDS: GateField[] = [
  { name: "approved", required: true, type: "boolean", question: "Should v2 ship?", value_type: "boolean", choices: null, multiple: false, format: null },
  { name: "reason", required: true, type: "string", question: "Why?", value_type: "string", choices: null, multiple: false, format: null },
  { name: "notes", required: false, type: "string", question: null, value_type: "string", choices: null, multiple: false, format: null },
];
const GATE: LocalChatGateBinding = { task_run_id: "run-1", step_name: "approve", execution_id: "exec-1", artifact: "approval", draftable: true };
gateFields.value = FIELDS;

const DRAFT: GateDraft = { execution_id: "exec-1", values: { approved: true }, missing: ["reason"], invalid: [], complete: false, updated_at: "2026-10-19T12:00:00.000Z" };
const at = (s: number) => new Date(Date.UTC(2026, 9, 19, 12, 0, s)).toISOString();
const status = (overrides: Partial<GateChatStatus> = {}): GateChatStatus => ({ phase: "drafting", attempt: 1, waitingExecutionId: "exec-1", waitingSince: at(0), draftUpdatedAt: at(0), ...overrides });

function seedSession(turns: number, overrides: Partial<ChatSession> = {}) {
  const messages: ChatMessage[] = [];
  for (let t = 1; t <= turns; t++) {
    messages.push({ kind: "user", text: `turn ${String(t)}`, timestamp: at(t * 2) }, { kind: "assistant", text: "ok", timestamp: at(t * 2 + 1) });
  }
  useChatStore.setState({
    sessions: {
      "gate-chat": { id: "gate-chat", label: "Resolve approve", messages, status: "open", harness: "claude", backendSessionId: "b1", providerResumeId: null, lifecycle: "idle", gate: GATE, ...overrides },
    },
  });
}

const renderSteering = (gateStatus = status()) => render(<GateSteering sessionId="gate-chat" gate={GATE} status={gateStatus} draft={DRAFT} />);

describe("GateSteering & GateDraftProgress", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    usePreferencesStore.setState({ gateSteeringThresholds: DEFAULT_GATE_STEERING_THRESHOLDS });
  });

  it("stays quiet below soft threshold, while streaming, or after draft update; hints once per stall", () => {
    seedSession(2); const { unmount: u1 } = renderSteering();
    expect(sendGateHiddenTurn).not.toHaveBeenCalled(); u1();

    seedSession(3, { lifecycle: "streaming" }); const { unmount: u2 } = renderSteering();
    expect(sendGateHiddenTurn).not.toHaveBeenCalled(); u2();

    seedSession(7); const { unmount: u3 } = renderSteering(status({ draftUpdatedAt: at(30) }));
    expect(sendGateHiddenTurn).not.toHaveBeenCalled(); u3();

    seedSession(3);
    const { rerender } = renderSteering();
    expect(sendGateHiddenTurn).toHaveBeenCalledExactlyOnceWith("gate-chat", "[Vertebrae steering] Still needed: reason (Why?). Acknowledge what the user said, then steer back to these.");
    rerender(<GateSteering sessionId="gate-chat" gate={GATE} status={status()} draft={DRAFT} />);
    expect(sendGateHiddenTurn).toHaveBeenCalledTimes(1);
    expect(screen.queryByTestId("gate-steering")).not.toBeInTheDocument();
  });

  it("offers remaining-field form, keeps dirty edits across agent progress, and submits answers", async () => {
    const user = userEvent.setup();
    seedSession(6);
    const { rerender } = renderSteering();
    expect(screen.getAllByTestId("gate-answer-field").map((f) => f.getAttribute("data-field"))).toEqual(["reason"]);
    await user.type(screen.getByRole("textbox"), "Rollback is ready");

    rerender(<GateSteering sessionId="gate-chat" gate={GATE} status={status({ draftUpdatedAt: at(10) })} draft={{ ...DRAFT, values: { approved: true, reason: "Agent" }, complete: true, missing: [] }} />);
    expect(screen.getByRole("textbox")).toHaveValue("Rollback is ready");

    sendGateHiddenTurn.mockClear();
    await user.click(screen.getByTestId("gate-steering-answer-form-submit"));
    expect(setGateDraft).toHaveBeenCalledWith("exec-1", { reason: "Rollback is ready" });
    expect(sendGateHiddenTurn).toHaveBeenCalledWith("gate-chat", '[Vertebrae form] The user answered: reason: "Rollback is ready".');
  });

  it("handles escape tier (two-click stop, keep-going reset) and custom thresholds", async () => {
    const user = userEvent.setup();
    seedSession(9);
    const { unmount } = renderSteering();
    expect(screen.getByTestId("gate-steering")).toHaveAttribute("data-tier", "escape");
    await user.click(screen.getByTestId("gate-steering-stop")); expect(stopRun).not.toHaveBeenCalled();
    await user.click(screen.getByTestId("gate-steering-stop")); expect(stopRun).toHaveBeenCalledWith({ task_run_id: "run-1", task_id: null });
    await user.click(screen.getByTestId("gate-steering-keep-going"));
    expect(screen.queryByTestId("gate-steering")).not.toBeInTheDocument();
    expect(required(useChatStore.getState().sessions["gate-chat"]).gateSteering?.resetAt).toEqual(expect.any(Number));
    unmount();

    act(() => usePreferencesStore.setState({ gateSteeringThresholds: { soft: 1, form: 2, escape: 3 } }));
    seedSession(2); renderSteering();
    expect(screen.getByTestId("gate-steering")).toHaveAttribute("data-tier", "form");
  });

  it("GateDraftProgress renders invalid/missing/optional/answered field states", () => {
    const { rerender } = render(<GateDraftProgress fields={FIELDS} attempt={2} draft={{ ...DRAFT, values: { approved: "maybe" }, invalid: [{ path: "/approved", message: "Type mismatch." }] }} />);
    expect(screen.getAllByTestId("gate-draft-field").map((r) => r.getAttribute("data-state"))).toEqual(["invalid", "missing", "optional"]);
    expect(screen.getByTestId("gate-draft-invalid")).toHaveTextContent("Type mismatch.");
    expect(screen.getByTestId("gate-draft-attempt")).toHaveTextContent("Attempt 2");

    rerender(<GateDraftProgress fields={FIELDS} attempt={1} draft={DRAFT} />);
    const approved = screen.getAllByTestId("gate-draft-field").find((r) => r.getAttribute("data-field") === "approved");
    expect(approved).toHaveAttribute("data-state", "answered");
    expect(approved).toHaveTextContent("Yes");
  });
});
