import { describe, expect, it } from "vitest";
import type { AtlasStep } from "../layout/types";
import {
  childSessionEntriesFor,
  routeDecisions,
  routeTransitionLabels,
  sessionEntriesFor,
  transitionSessionEntriesFor,
  transitionSessionLabels,
} from "./routeSessions";

describe("routeSessions", () => {
  it("parses route rules and default decisions with session directives", () => {
    const cfg = {
      rules: [
        { id: "retry", transition: { type: "intra_workflow", step_id: "s1" }, session: { mode: "resume", step_id: "s0" } },
        { id: "ship", transition: { type: "inter_workflow", workflow_id: "wf-2" } },
      ],
      default: { transition: { type: "intra_workflow", step_id: "s2" }, session: { mode: "fork" } },
    };
    const decisions = routeDecisions(cfg);
    expect(decisions).toHaveLength(3);
    expect(decisions[0]).toMatchObject({ label: "retry", targetStepId: "s1", session: { mode: "resume", stepId: "s0" } });
    expect(decisions[1]).toMatchObject({ label: "ship", targetWorkflowId: "wf-2", session: null });
    expect(decisions[2]).toMatchObject({ key: "default", targetStepId: "s2", session: { mode: "fork", stepId: null } });

    const labels = routeTransitionLabels(cfg);
    expect(labels.get("s1")).toBe("retry · resume");
    expect(labels.get("s2")).toBe("default · fork");
  });

  it("collects conversation entries from route, wait_children, and transition sessions", () => {
    const cfg = {
      rules: [{ id: "r1", transition: { type: "intra_workflow", step_id: "s2" }, session: { mode: "resume", step_id: "s1" } }],
    };
    expect(sessionEntriesFor("s2", [{ routeStepId: "r", routeConfig: cfg }])[0]?.role).toBe("destination");
    expect(sessionEntriesFor("s1", [{ routeStepId: "r", routeConfig: cfg }])[0]?.role).toBe("source");

    const children = childSessionEntriesFor("s1", [{ waitStepId: "w1", session: { mode: "fork", step_id: "s1" } }]);
    expect(children).toHaveLength(1);
    expect(children[0]?.fromStepId).toBe("w1");

    const step: AtlasStep = {
      id: "wf.s1", stepId: "s1", workflowId: "wf", name: "Plan", stepType: "llm_inference",
      kind: "llm", role: "entry", order: 0, transitionsTo: ["s2"],
      transitionSessions: { s2: { mode: "resume", step_id: "s1" } }, total: 0, running: 0,
    };
    expect(transitionSessionLabels(step.transitionSessions, (id) => (id === "s1" ? "Plan" : id)).get("s2")).toBe("resume · Plan");
    expect(transitionSessionEntriesFor("s2", [step])[0]?.role).toBe("destination");
    expect(transitionSessionEntriesFor("s1", [step])[0]?.role).toBe("source");
  });
});
