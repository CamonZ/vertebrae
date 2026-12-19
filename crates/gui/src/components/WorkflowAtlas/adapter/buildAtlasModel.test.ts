import { describe, expect, it } from "vitest";
import type { PipelineStep, PipelineSummary, PipelineWorkflow } from "../../../bindings";
import { UNPHASED } from "../layout/types";
import { buildAtlasModel, kindFor, roleFor, stepRef } from "./buildAtlasModel";

const mkStep = (id: string, workflowId: string, order: number, overrides: Partial<PipelineStep> = {}): PipelineStep => ({
  id, name: id, workflow_id: workflowId, goal: null, step_order: order, step_type: "llm_inference",
  transitions_to: [], transition_sessions: {}, task_counts: { epic: 0, ticket: 0, task: 0 },
  pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 }, active_count: 0, ...overrides,
});

const mkWf = (id: string, steps: PipelineStep[], overrides: Partial<PipelineWorkflow> = {}): PipelineWorkflow => ({
  id, name: id, description: null, initial_step_id: steps[0]?.id ?? null, kanban_column: null,
  factory_name: null, is_default: false, display_order: 0, workflow_steps: steps, transitions: [], ...overrides,
});

describe("buildAtlasModel", () => {
  it("maps StepType to Atlas kind and step position to role", () => {
    expect(kindFor({ step_type: "llm_inference" })).toBe("llm");
    expect(kindFor({ step_type: "structured_inference" })).toBe("structured");
    expect(kindFor({ step_type: "execute" })).toBe("execute");
    expect(kindFor({ step_type: "route" })).toBe("route");
    expect(kindFor({ step_type: "human_input" })).toBe("human");
    expect(kindFor({ step_type: "wait_children" })).toBe("wait");
    expect(kindFor({ step_type: "stop" })).toBe("stop");
    expect(kindFor({ step_type: "finish" })).toBe("finish");
    expect(kindFor({ step_type: null })).toBe("llm");
    expect(kindFor({ step_type: "custom_unknown" })).toBe("llm");

    expect(roleFor("llm", true)).toBe("entry");
    expect(roleFor("route", false)).toBe("exit");
    expect(roleFor("finish", false)).toBe("exit");
    expect(roleFor("llm", false)).toBe("process");
  });

  it("orders phases topologically with Unphased last and sums real task counts", () => {
    const summary: PipelineSummary = {
      workflows: [
        mkWf("wf-u", [mkStep("u1", "wf-u", 0)], { name: "   ", kanban_column: null, display_order: 0 }),
        mkWf("wf-b", [mkStep("b1", "wf-b", 0, { pipeline_counts: { epic: 1, ticket: 2, task: 3, active: 2 } })], {
          name: "Review", kanban_column: "review", display_order: 1,
        }),
        mkWf("wf-a", [mkStep("a1", "wf-a", 0)], {
          name: "Build", kanban_column: "build", display_order: 2,
          transitions: [{ id: "t1", from_workflow_id: "wf-a", to_workflow_id: "wf-b", target_step_id: "b1", label: "done" }],
        }),
      ],
    };
    const model = buildAtlasModel(summary);
    expect(model.phases.map((p) => p.name)).toEqual(["build", "review", UNPHASED]);
    expect(model.workflows.find((w) => w.id === "wf-u")?.name).toBe("Unnamed workflow");
    expect(model.workflows.find((w) => w.id === "wf-b")).toMatchObject({ total: 6, running: 2 });
    expect(model.edges.find((e) => e.id === "X_t1")).toMatchObject({
      kind: "cross", from: stepRef("wf-a", "a1"), to: stepRef("wf-b", "b1"), label: "done",
    });
  });

  it("synthesizes loop, route branch, and forward session/route labels", () => {
    const summary: PipelineSummary = {
      workflows: [
        mkWf("wf", [
          mkStep("s1", "wf", 0, {
            name: "Plan", transitions_to: ["s2"],
            transition_sessions: { s2: { mode: "resume", step_id: "s1" } },
          }),
          mkStep("s2", "wf", 1, { name: "Route", step_type: "route", transitions_to: ["s1", "s3", "s4"] }),
          mkStep("s3", "wf", 2, { name: "Work" }),
          mkStep("s4", "wf", 3, { name: "Done", step_type: "finish" }),
        ]),
      ],
    };
    const routeConfigs = new Map([
      ["s2", {
        rules: [
          { id: "retry", transition: { type: "intra_workflow", step_id: "s1" }, session: { mode: "resume" } },
          { id: "skip", transition: { type: "intra_workflow", step_id: "s4" } },
        ],
        default: { transition: { type: "intra_workflow", step_id: "s3" } },
      }],
    ]);
    const model = buildAtlasModel(summary, routeConfigs);
    expect(model.edges.find((e) => e.kind === "loop")).toMatchObject({ from: "wf.s2", to: "wf.s1", label: "retry · resume" });
    expect(model.edges.find((e) => e.kind === "branch")).toMatchObject({ from: "wf.s2", to: "wf.s4", label: "skip · new" });
    expect(model.forwardLabels?.["wf.s1->wf.s2"]).toBe("resume · Plan");
    expect(model.forwardLabels?.["wf.s2->wf.s3"]).toBe("default · new");
  });
});
