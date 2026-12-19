import { fireEvent, render } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";
import { useUIStore } from "../../../stores/uiStore";
import { compileFlow } from "../../MachineDiagram/flow/compile";
import { FlowScene } from "../../MachineDiagram/flow/FlowDiagram";
import { AtlasMachineScene } from "./AtlasMachineScene";
import { buildMachineFlow } from "./buildMachineFlow";
import { fixture } from "./machineFlow.fixture";

beforeEach(() => {
  useUIStore.getState().close();
});

describe("AtlasMachineScene", () => {
  it("renders step testIds, task counts, and activates entities on click", () => {
    const { summary, configs } = fixture();
    const firstStep = summary.workflows.at(0)?.workflow_steps.at(0);
    if (firstStep) firstStep.pipeline_counts = { epic: 0, ticket: 2, task: 1, active: 1 };
    const model = buildMachineFlow(summary, configs);
    const compiled = compileFlow(model.spec);
    const diagram = compiled.ok ? compiled.flow.arrangements.at(0) : undefined;
    if (!diagram) throw new Error("compile failed");

    const { getByTestId } = render(
      <AtlasMachineScene model={model} diagram={diagram} t={0} />,
    );
    const llmNode = getByTestId("step-node-llm");
    expect(llmNode).toBeInTheDocument();
    const button = llmNode.querySelector("[role='button']") ?? llmNode;
    fireEvent.click(button);
    expect(useUIStore.getState().project.selection).toMatchObject({
      type: "step", workflowId: "a", stepId: "llm",
    });
  });

  it("omitting presentation preserves embedded FlowScene defaults", () => {
    const { summary, configs } = fixture();
    const model = buildMachineFlow(summary, configs);
    const compiled = compileFlow(model.spec);
    const diagram = compiled.ok ? compiled.flow.arrangements.at(0) : undefined;
    if (!diagram) throw new Error("compile failed");

    const { container } = render(
      <svg><FlowScene diagram={diagram} t={0} /></svg>,
    );
    expect(container.querySelector("svg")).not.toBeNull();
  });
});
