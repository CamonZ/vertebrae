import { describe, expect, it } from "vitest";
import { createMockStep, createMockTask, createMockWorkflow } from "../test/test-utils";
import { resolveTaskLocation, taskLocationStepLabel, taskLocationWorkflowLabel } from "./taskLocation";

describe("resolveTaskLocation", () => {
  const step = createMockStep({ id: "step-1", workflow_id: "workflow-from-step", name: "Renamed step", step_type: "llm_inference" });
  const workflow = createMockWorkflow({ id: "workflow-from-step", name: "Renamed workflow" });

  it("derives workflow from Step.workflow_id and preserves finish step_type", () => {
    expect(resolveTaskLocation(createMockTask({ workflow_id: null, current_step_id: "step-1" }), step, workflow)).toMatchObject({
      status: "assigned",
      workflowId: "workflow-from-step",
      workflowName: "Renamed workflow",
      stepName: "Renamed step",
      stepType: "llm_inference",
    });

    const finish = createMockStep({ id: "finish-1", workflow_id: "workflow-from-step", name: "Finish", step_type: "finish" });
    expect(
      resolveTaskLocation(
        createMockTask({ workflow_id: workflow.id ?? null, current_step_id: finish.id ?? null }),
        finish,
        workflow
      )
    ).toMatchObject({ status: "assigned", stepType: "finish" });
  });

  it("handles missing cache records, unassigned tasks, and missing current step", () => {
    const stale = resolveTaskLocation(
      createMockTask({
        workflow_id: "workflow-old",
        current_step_id: "step-old",
        workflow_name: "Old workflow",
        step_name: "Old step",
        step_type: "llm_inference",
      }),
      undefined,
      undefined
    );
    expect(stale.status).toBe("unavailable");
    expect(taskLocationWorkflowLabel(stale)).toBe("Unavailable");
    expect(taskLocationStepLabel(stale)).toBe("Unavailable");

    const unassigned = resolveTaskLocation(createMockTask({ workflow_id: null, current_step_id: null }), undefined, undefined);
    expect(unassigned).toMatchObject({ status: "unassigned", workflowId: null, stepId: null });
    expect(taskLocationWorkflowLabel(unassigned)).toBe("Unassigned");
    expect(taskLocationStepLabel(unassigned)).toBe("Unassigned");

    expect(
      resolveTaskLocation(createMockTask({ workflow_id: workflow.id ?? null, current_step_id: null }), undefined, workflow)
    ).toMatchObject({ status: "unavailable", workflowName: "Renamed workflow", stepName: null });
  });
});
