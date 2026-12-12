import { testProjectScope } from "../../../test/test-utils";
import { createMockAgentConfig } from "../../../test/test-utils";
import {
  fireEvent,
  render,
  screen,
  waitFor,
  within,
} from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  PipelineStep,
  PipelineSummary,
  PipelineWorkflow,
  Step,
  StepHarness,
} from "../../../bindings";
import { commands } from "../../../bindings";
import { buildAtlasModel } from "../adapter/buildAtlasModel";
import { StepInspector } from "./StepInspector";
import { WorkflowInspector } from "./WorkflowInspector";
import type { AtlasSelection } from "./selection";

// Save/validation integration tests use a native input adapter; real Pierre
// shadow-DOM behavior is exercised separately in PanelCode/browser checks.
vi.mock("../../shared/PanelCode", () => ({
  PanelCode: ({
    source,
    language,
    label,
    onChange,
    error,
  }: import("../../shared/PanelCode").PanelCodeProps) =>
    onChange ? (
      <textarea
        aria-label={label}
        value={source}
        onChange={(event) => onChange(event.target.value)}
        aria-invalid={!!error}
        aria-describedby={error ? "step-editor-error" : undefined}
      />
    ) : (
      <pre data-language={language}>{source}</pre>
    ),
}));

/* `useStep` (from the hooks barrel) hits the Tauri bridge — mock it. */
vi.mock("../../../hooks", () => ({ useStep: vi.fn(), useSteps: vi.fn() }));
vi.mock("../../../bindings", () => ({
  commands: {
    createStep: vi.fn(),
    getSharedSettings: vi
      .fn()
      .mockResolvedValue({ status: "ok", data: { acp_providers: [] } }),
    updateStep: vi.fn(),
    deleteStep: vi.fn(),
    updateWorkflow: vi.fn(),
  },
}));
import { useStep, useSteps } from "../../../hooks";

/* ── fixtures ──────────────────────────────────────────────────── */

function makeStep(
  id: string,
  workflowId: string,
  order: number,
  overrides: Partial<PipelineStep> = {}
): PipelineStep {
  return {
    id,
    name: id,
    workflow_id: workflowId,
    goal: null,
    step_order: order,
    step_type: "llm_inference",
    transitions_to: [],
    transition_sessions: {},
    task_counts: { epic: 0, ticket: 0, task: 0 },
    pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 },
    active_count: 0,
    ...overrides,
  };
}

function makeWorkflow(
  id: string,
  steps: PipelineStep[],
  overrides: Partial<PipelineWorkflow> = {}
): PipelineWorkflow {
  return {
    id,
    name: id,
    description: null,
    initial_step_id: steps[0]?.id ?? null,
    kanban_column: null,
    factory_name: null,
    is_default: false,
    display_order: 0,
    workflow_steps: steps,
    transitions: [],
    ...overrides,
  };
}

const SUMMARY: PipelineSummary = {
  workflows: [
    makeWorkflow(
      "wf-build",
      [
        makeStep("s1", "wf-build", 0, {
          name: "Plan",
          // total = ticket + task = 1 + 2 = 3; running = 1
          pipeline_counts: { epic: 0, ticket: 1, task: 2, active: 1 },
        }),
        makeStep("s2", "wf-build", 1, {
          name: "Execute",
          transitions_to: ["s1"], // backward → loop
        }),
        makeStep("s3", "wf-build", 2, {
          name: "Ship",
          step_type: "route",
        }),
      ],
      { kanban_column: "Build", description: "Builds things." }
    ),
    makeWorkflow(
      "wf-review",
      [makeStep("r1", "wf-review", 0, { name: "Review" })],
      { kanban_column: "Review" }
    ),
  ],
};
// cross-workflow handoff wf-build → wf-review (declared on the source workflow).
SUMMARY.workflows[0].transitions = [
  {
    id: "t1",
    from_workflow_id: "wf-build",
    to_workflow_id: "wf-review",
    target_step_id: "r1",
    label: "approved",
  },
];

const MODEL = buildAtlasModel(SUMMARY);
const SESSION_ROUTE = {
  version: 1,
  match_policy: "exactly_one",
  rules: [
    {
      id: "again",
      transition: { type: "intra_workflow", step_id: "s1" },
      session: { mode: "resume" },
    },
    {
      id: "revise",
      transition: { type: "intra_workflow", step_id: "s2" },
      session: { mode: "resume", step_id: "s1" },
    },
    {
      id: "handoff",
      transition: { type: "inter_workflow", workflow_id: "wf-review" },
      session: { mode: "resume", step_id: "s1" },
    },
    { id: "plain", transition: { type: "intra_workflow", step_id: "s1" } },
  ],
  default: {
    transition: { type: "intra_workflow", step_id: "s2" },
    session: { mode: "fork" },
  },
};
const STOP_MODEL = buildAtlasModel({
  workflows: [
    makeWorkflow("wf-stop", [
      makeStep("pause", "wf-stop", 0, {
        name: "Pause run",
        step_type: "stop",
        transitions_to: ["next"],
      }),
      makeStep("next", "wf-stop", 1, { name: "Continue" }),
    ]),
  ],
});
const EXECUTE_MODEL = buildAtlasModel({
  workflows: [
    makeWorkflow("wf-execute", [
      makeStep("script-step", "wf-execute", 0, {
        name: "Run script",
        step_type: "execute",
      }),
    ]),
  ],
});

const stepFixture = (overrides: Partial<Step> = {}): Step => ({
  id: "s1",
  name: "Plan",
  workflow_id: "wf-build",
  goal: "Lay out the plan",
  step_type: "llm_inference",
  harness: null,
  config: {
    version: 1,
    prompt: "Plan for {{ task.title }}",
    output_schema: null,
    agents: ["planner"],
    skills: ["estimate"],
    agent_config: createMockAgentConfig({ model: "claude-opus" }),
  },
  transitions_to: [],
  transition_sessions: {},
  order: 0,
  created_at: null,
  updated_at: null,
  ...overrides,
});

function mockUseStep(step: Step | null, isLoading = false) {
  vi.mocked(useStep).mockReturnValue({
    step,
    isLoading,
    error: null,
    refetch: vi.fn(),
    applyUpdate: vi.fn(),
  });
}

beforeEach(() => {
  vi.clearAllMocks();
  vi.mocked(commands.updateWorkflow).mockResolvedValue({
    status: "ok",
    data: null,
  });
  vi.mocked(commands.updateStep).mockResolvedValue({
    status: "ok",
    data: null,
  });
  vi.mocked(commands.createStep).mockResolvedValue({
    status: "ok",
    data: stepFixture({ id: "new-step" }),
  });
  mockUseStep(stepFixture());
  vi.mocked(useSteps).mockReturnValue([]);
});

describe("WorkflowInspector", () => {
  it.each([
    ["llm_inference", {}],
    ["route", {}],
    ["wait_children", {}],
    ["finish", null],
  ] as const)("creates %s with its config shape", async (stepType, config) => {
    render(
      <WorkflowInspector
        model={MODEL}
        workflowId="wf-build"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Add step" }));
    fireEvent.change(screen.getByLabelText("Name"), {
      target: { value: "New step" },
    });
    fireEvent.change(screen.getByLabelText("Type"), {
      target: { value: stepType },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));
    await waitFor(() =>
      expect(commands.createStep).toHaveBeenCalledWith(
        expect.objectContaining({ step_type: stepType, config }),
        testProjectScope
      )
    );
  });

  it.each(["claude", "codex", "typesafe", "acp"] as const)(
    "creates a step with the explicit %s harness",
    async (harness: StepHarness) => {
      if (harness === "acp") {
        vi.mocked(commands.getSharedSettings).mockResolvedValueOnce({
          status: "ok",
          data: {
            decision_model: {
              enabled: false,
              provider: "",
              model: "",
              harness: null,
              validation_error: null,
            },
            revision: "fixture",
            path: "/fixture/config.toml",
            connection_url: "",
            has_connection_token: false,
            effective_connection_url: "",
            connection_url_override: false,
            connection_token_override: false,
            typesafe_url: "",
            typesafe_endpoint_hidden: false,
            has_typesafe_key: false,
            typesafe_key_storage: "",
            credential_warning: null,
            typesafe_key_override: false,
            typesafe_url_override: false,
            providers: [],
            observability: {
              enabled: false,
              endpoint: "",
              protocol: "",
              signals: [],
              subsystems: [],
              level: "info",
              capture_message_content: false,
            },
            acp_providers: [
              {
                id: "gemini-neon",
                name: "Gemini Neon",
                executable: "neon",
                args: [],
                models: ["agent-model"],
              },
            ],
          },
        });
      }
      render(
        <WorkflowInspector
          model={MODEL}
          workflowId="wf-build"
          onSelect={vi.fn()}
          onClose={vi.fn()}
        />
      );
      fireEvent.click(screen.getByRole("button", { name: "Add step" }));
      fireEvent.change(screen.getByLabelText("Name"), {
        target: { value: "Harness step" },
      });
      fireEvent.change(screen.getByLabelText("Step harness"), {
        target: { value: harness },
      });
      if (harness === "acp") {
        fireEvent.change(screen.getByLabelText("ACP provider"), {
          target: { value: "gemini-neon" },
        });
        const model = screen.getByLabelText("Model");
        await waitFor(() => {
          const options = document.getElementById(model.getAttribute("list")!);
          expect(
            options?.querySelector('option[value="agent-model"]')
          ).toBeInTheDocument();
        });
        fireEvent.change(screen.getByLabelText("Model"), {
          target: { value: "agent-model" },
        });
        fireEvent.change(screen.getByLabelText("Reasoning effort"), {
          target: { value: "medium" },
        });
      }
      fireEvent.click(screen.getByRole("button", { name: "Create step" }));

      await waitFor(() =>
        expect(commands.createStep).toHaveBeenCalledWith(
          expect.objectContaining(
            harness === "acp"
              ? {
                  harness,
                  config: expect.objectContaining({
                    agent_config: expect.objectContaining({
                      provider: "gemini-neon",
                      model: "agent-model",
                      reasoning_effort: "medium",
                    }),
                  }),
                }
              : { harness }
          ),
          testProjectScope
        )
      );
    }
  );

  it("creates structured_inference with provider, model, state, and questions", async () => {
    render(
      <WorkflowInspector
        model={MODEL}
        workflowId="wf-build"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Add step" }));
    fireEvent.change(screen.getByLabelText("Name"), {
      target: { value: "Classify" },
    });
    fireEvent.change(screen.getByLabelText("Type"), {
      target: { value: "structured_inference" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));
    expect(
      screen.getByText(
        "Structured inference steps require provider, model, state, and questions."
      )
    ).toBeInTheDocument();
    expect(commands.createStep).not.toHaveBeenCalled();

    fireEvent.change(screen.getByLabelText("Provider"), {
      target: { value: "typesafe" },
    });
    fireEvent.change(screen.getByLabelText("Model"), {
      target: { value: "jev" },
    });
    fireEvent.change(screen.getByLabelText(/^State/), {
      target: { value: "{{ task.title }}" },
    });
    fireEvent.change(screen.getByLabelText("Questions"), {
      target: { value: '{"type":"object"}' },
    });
    fireEvent.click(screen.getByRole("button", { name: "Create step" }));
    await waitFor(() =>
      expect(commands.createStep).toHaveBeenCalledWith(
        expect.objectContaining({
          step_type: "structured_inference",
          config: {
            provider: "typesafe",
            model: "jev",
            state: "{{ task.title }}",
            questions: { type: "object" },
          },
        }),
        testProjectScope
      )
    );
  });

  it("shows the workflow factory name", () => {
    const model = buildAtlasModel({
      workflows: [
        makeWorkflow("wf-build", [], { factory_name: "Shared Factory" }),
      ],
    });

    render(
      <WorkflowInspector
        model={model}
        workflowId="wf-build"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );

    expect(screen.getByTestId("factory-name-value")).toHaveTextContent(
      "Shared Factory"
    );
  });

  it("updates the workflow factory name", async () => {
    const model = buildAtlasModel({
      workflows: [makeWorkflow("wf-build", [])],
    });

    render(
      <WorkflowInspector
        model={model}
        workflowId="wf-build"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByRole("textbox", { name: "Factory name" }), {
      target: { value: "Updated Factory" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save factory name" }));

    await waitFor(() =>
      expect(commands.updateWorkflow).toHaveBeenCalledWith(testProjectScope, {
        workflow_id: "wf-build",
        name: null,
        description: null,
        order: null,
        is_default: null,
        kanban_column: null,
        factory_name: "Updated Factory",
        clear_factory_name: false,
      })
    );
  });

  it("renders the workflow's name, phase, step list, and routes", () => {
    const { container } = render(
      <WorkflowInspector
        model={MODEL}
        workflowId="wf-build"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );

    expect(
      screen.getByText("wf-build", { selector: ".wfd-title" })
    ).toBeInTheDocument();
    expect(screen.getByText("Builds things.")).toBeInTheDocument();
    // step list (kind-colored buttons) — scoped, since step names also appear in
    // the loop-back row now that loop-backs render step names (not uuids).
    const stepList = container.querySelector(".wfd-steps") as HTMLElement;
    expect(within(stepList).getByText("Plan")).toBeInTheDocument();
    expect(within(stepList).getByText("Execute")).toBeInTheDocument();
    expect(within(stepList).getByText("Ship")).toBeInTheDocument();
    // task counts: 3 parked, 1 running (s1 carries ticket 1 + task 2, active 1)
    expect(screen.getByText("3 · 1")).toBeInTheDocument();
    expect(screen.getByText("1 running")).toBeInTheDocument();
    // routes out section names the target workflow
    expect(screen.getByText("wf-review")).toBeInTheDocument();
    // loop-back surfaced (sub line + section label)
    expect(screen.getAllByText(/loop-back/i).length).toBeGreaterThan(0);
    // loop-back row shows step NAMES (Execute → Plan), never a raw uuid
    const loopRow = container.querySelector(".wfd-tr.loop") as HTMLElement;
    expect(loopRow.textContent).toContain("Execute");
    expect(loopRow.textContent).toContain("Plan");
    expect(loopRow.textContent).not.toMatch(/[0-9a-f]{8}-[0-9a-f]{4}/i);
    // carries the kindspine + data-no-pan
    const root = document.querySelector(".wfd.kindspine");
    expect(root).toHaveAttribute("data-no-pan");
  });

  it("walks the topology: clicking a step row selects that step", () => {
    const onSelect = vi.fn();
    const { container } = render(
      <WorkflowInspector
        model={MODEL}
        workflowId="wf-build"
        onSelect={onSelect}
        onClose={vi.fn()}
      />
    );

    const stepList = container.querySelector(".wfd-steps") as HTMLElement;
    fireEvent.click(within(stepList).getByText("Execute"));
    expect(onSelect).toHaveBeenCalledWith({
      type: "step",
      workflowId: "wf-build",
      stepId: "s2",
    });
  });

  it("walks the topology: clicking an out-route selects the target workflow", () => {
    const onSelect = vi.fn();
    render(
      <WorkflowInspector
        model={MODEL}
        workflowId="wf-build"
        onSelect={onSelect}
        onClose={vi.fn()}
      />
    );

    fireEvent.click(screen.getByText("wf-review"));
    expect(onSelect).toHaveBeenCalledWith({
      type: "workflow",
      workflowId: "wf-review",
    });
  });

  it("renders a close button that invokes onClose", () => {
    const onClose = vi.fn();
    render(
      <WorkflowInspector
        model={MODEL}
        workflowId="wf-build"
        onSelect={vi.fn()}
        onClose={onClose}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Close panel" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("emits onHoverEdge with the edge id on enter and null on leave", () => {
    const onHoverEdge = vi.fn();
    render(
      <WorkflowInspector
        model={MODEL}
        workflowId="wf-build"
        onSelect={vi.fn()}
        onClose={vi.fn()}
        onHoverEdge={onHoverEdge}
      />
    );
    // the single out-route row → wf-review
    const row = screen.getByText("wf-review").closest("button")!;
    fireEvent.mouseEnter(row);
    expect(onHoverEdge).toHaveBeenCalledTimes(1);
    const edgeId = onHoverEdge.mock.calls[0][0];
    expect(typeof edgeId).toBe("string");
    // it names a real model edge
    expect(MODEL.edges.some((e) => e.id === edgeId)).toBe(true);

    fireEvent.mouseLeave(row);
    expect(onHoverEdge).toHaveBeenLastCalledWith(null);
  });

  it("shows a 'default' badge only for the default workflow", () => {
    // MODEL's workflows are not default → no badge.
    const { rerender } = render(
      <WorkflowInspector
        model={MODEL}
        workflowId="wf-build"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.queryByText("default")).not.toBeInTheDocument();

    const defaultModel = buildAtlasModel({
      workflows: [
        makeWorkflow(
          "wf-def",
          [makeStep("s1", "wf-def", 0, { name: "Plan" })],
          { is_default: true, kanban_column: "Build" }
        ),
      ],
    });
    rerender(
      <WorkflowInspector
        model={defaultModel}
        workflowId="wf-def"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByText("default")).toBeInTheDocument();
  });
});

describe("StepInspector", () => {
  it("shows that an omitted harness uses the Sacrum default", () => {
    mockUseStep(stepFixture({ harness: null }));
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByTestId("step-harness-value")).toHaveTextContent(
      "Sacrum default"
    );
  });

  it("renders goal, prompt, agents, skills, model, and transitions from useStep", () => {
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );

    expect(screen.getByText("Plan")).toBeInTheDocument();
    expect(screen.getByText("Lay out the plan")).toBeInTheDocument();
    // prompt rendered via LiquidHighlight
    expect(screen.getByTestId("liquid-highlight")).toBeInTheDocument();
    expect(screen.getByText("planner")).toBeInTheDocument();
    expect(screen.getByText("estimate")).toBeInTheDocument();
    expect(screen.getByText("claude-opus")).toBeInTheDocument();
    // task counts in the overview: 3 parked, 1 running
    expect(screen.getByText("Tasks parked")).toBeInTheDocument();
    expect(screen.getByText("Running")).toBeInTheDocument();
    expect(document.querySelector(".wfd-status.live")).toBeInTheDocument();
    // implicit forward transition to the next step
    expect(screen.getByText("Execute")).toBeInTheDocument();
    // carries the kind carrier + data-no-pan
    const root = document.querySelector(".wfd.kindspine");
    expect(root).toHaveAttribute("data-no-pan");
    expect(root).toHaveClass("k-llm"); // s1's real backend step type
  });

  it("shows placeholders when config is absent", () => {
    mockUseStep(
      stepFixture({
        goal: null,
        config: {
          version: 1,
          prompt: null,
          output_schema: null,
          agents: [],
          skills: [],
          agent_config: createMockAgentConfig({ model: null }),
        },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByText("No goal set")).toBeInTheDocument();
    expect(screen.getByText("No prompt")).toBeInTheDocument();
    expect(screen.getByText("No agents")).toBeInTheDocument();
    expect(screen.getByText("No skills")).toBeInTheDocument();
    expect(screen.getByText("No output schema")).toBeInTheDocument();
  });

  it("renders the structured output schema tree when present", () => {
    mockUseStep(
      stepFixture({
        config: {
          version: 1,
          prompt: null,
          agents: [],
          skills: [],
          agent_config: createMockAgentConfig({ model: null }),
          output_schema: {
            type: "object",
            properties: { verdict: { type: "string" } },
            required: ["verdict"],
          },
        },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByText("Output schema")).toBeInTheDocument();
    expect(screen.getByTestId("schema-tree")).toBeInTheDocument();
    expect(screen.getByTestId("schema-node-verdict")).toBeInTheDocument();
  });

  it("renders nested route configuration and its unconfigured draft state", () => {
    const configured = {
      version: 1,
      rules: [
        {
          when: { kind: "result", path: "$.decision" },
          then: { kind: "step", step_id: "approved" },
        },
      ],
      future: { nested: ["keep", 2, false, null] },
    };
    mockUseStep(
      stepFixture({
        id: "s3",
        name: "Ship",
        step_type: "route",
        config: { version: 1, route_config: configured },
      })
    );
    const { rerender } = render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s3"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );

    expect(screen.getByTestId("route-config-value")).toHaveTextContent(
      "$.decision"
    );
    expect(screen.getByTestId("route-config-value")).toHaveTextContent(
      '"future"'
    );

    mockUseStep(
      stepFixture({
        id: "s3",
        name: "Ship",
        step_type: "route",
        config: { version: 1, route_config: null },
      })
    );
    rerender(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s3"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByTestId("route-config-unconfigured")).toHaveTextContent(
      "Unconfigured route draft"
    );
  });

  it("lists a route branch as a forward transition that selects its step", () => {
    const branchModel = buildAtlasModel({
      workflows: [
        makeWorkflow("wf-branch", [
          makeStep("route", "wf-branch", 0, {
            name: "Router",
            step_type: "route",
            transitions_to: ["next", "end"],
          }),
          makeStep("next", "wf-branch", 1, { name: "Next" }),
          makeStep("end", "wf-branch", 2, {
            name: "End",
            step_type: "finish",
          }),
        ]),
      ],
    });
    const onSelect = vi.fn();
    mockUseStep(
      stepFixture({
        id: "route",
        name: "Router",
        step_type: "route",
        config: { version: 1, route_config: null },
      })
    );
    render(
      <StepInspector
        model={branchModel}
        workflowId="wf-branch"
        stepId="route"
        onSelect={onSelect}
        onClose={vi.fn()}
      />
    );
    const end = screen.getByRole("button", { name: /End/ });
    expect(end).not.toHaveClass("loop");
    fireEvent.click(end);
    expect(onSelect).toHaveBeenCalledWith({
      type: "step",
      workflowId: "wf-branch",
      stepId: "end",
    });
  });

  it("lists each route decision's target and session directive", () => {
    const onSelect = vi.fn();
    mockUseStep(
      stepFixture({
        id: "s3",
        name: "Ship",
        step_type: "route",
        config: { version: 1, route_config: SESSION_ROUTE },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s3"
        onSelect={onSelect}
        onClose={vi.fn()}
      />
    );

    const rows = screen.getAllByTestId("route-decision");
    expect(rows.map((row) => row.textContent)).toEqual([
      "again→Planresume",
      "revise→Executeresume · Plan",
      "handoff→wf-reviewresume · Plan",
      "plain→Plannew (implicit)",
      "default→Executefork",
    ]);
    fireEvent.click(within(rows[1]).getByRole("button", { name: /Execute/ }));
    expect(onSelect).toHaveBeenCalledWith({
      type: "step",
      workflowId: "wf-build",
      stepId: "s2",
    });
  });

  it("shows the route decisions that enter an llm step or continue its conversation", () => {
    const onSelect = vi.fn();
    vi.mocked(useSteps).mockReturnValue([
      stepFixture({
        id: "s3",
        name: "Ship",
        step_type: "route",
        config: { version: 1, route_config: SESSION_ROUTE },
      }),
    ]);
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={onSelect}
        onClose={vi.fn()}
      />
    );

    expect(useSteps).toHaveBeenCalledWith(["s3"], true);
    const entries = screen.getAllByTestId("step-conversation-entry");
    expect(entries.map((entry) => entry.textContent)).toEqual([
      "Ship · againresume",
      "Ship · reviseresume → Execute",
      "Ship · handoffresume → wf-review",
      "Ship · plainnew (implicit)",
    ]);
    fireEvent.click(within(entries[0]).getByRole("button"));
    expect(onSelect).toHaveBeenCalledWith({
      type: "step",
      workflowId: "wf-build",
      stepId: "s3",
    });
  });

  it("shows transition session directives on transitions and in Conversation", () => {
    const model = buildAtlasModel({
      workflows: [
        makeWorkflow("wf-edit", [
          makeStep("d", "wf-edit", 0, {
            name: "Draft",
            transitions_to: ["v"],
            transition_sessions: { v: { mode: "resume", step_id: "d" } },
          }),
          makeStep("v", "wf-edit", 1, {
            name: "Revise",
            transitions_to: ["d"],
            transition_sessions: { d: { mode: "fork", step_id: null } },
          }),
        ]),
      ],
    });
    const renderStep = (stepId: string) =>
      render(
        <StepInspector
          model={model}
          workflowId="wf-edit"
          stepId={stepId}
          onSelect={vi.fn()}
          onClose={vi.fn()}
        />
      );

    const draft = renderStep("d");
    expect(
      screen
        .getAllByTestId("step-transition-session")
        .map((tag) => tag.textContent)
    ).toEqual(["resume · Draft"]);
    expect(
      screen
        .getAllByTestId("step-conversation-entry")
        .map((entry) => entry.textContent)
    ).toEqual(["Draft · transitionresume → Revise", "Revise · transitionfork"]);
    draft.unmount();

    renderStep("v");
    expect(
      screen
        .getAllByTestId("step-transition-session")
        .map((tag) => tag.textContent)
    ).toEqual(["fork"]);
    expect(
      screen
        .getAllByTestId("step-conversation-entry")
        .map((entry) => entry.textContent)
    ).toEqual(["Draft · transitionresume · Draft"]);
  });

  it("shows the conversation a wait_children step's children fork", () => {
    const onSelect = vi.fn();
    const model = buildAtlasModel({
      workflows: [
        makeWorkflow("wf-parent", [
          makeStep("plan", "wf-parent", 0, { name: "Plan" }),
          makeStep("wait", "wf-parent", 1, {
            name: "Wait",
            step_type: "wait_children",
          }),
        ]),
      ],
    });
    const waitStep = stepFixture({
      id: "wait",
      name: "Wait",
      workflow_id: "wf-parent",
      step_type: "wait_children",
      config: {
        version: 1,
        output_schema: null,
        session: { mode: "fork", step_id: "plan" },
      },
    });
    mockUseStep(waitStep);
    const wait = render(
      <StepInspector
        model={model}
        workflowId="wf-parent"
        stepId="wait"
        onSelect={onSelect}
        onClose={vi.fn()}
      />
    );
    const section = screen.getByTestId("children-session-section");
    expect(section).toHaveTextContent("forkPlan");
    fireEvent.click(within(section).getByRole("button", { name: "Plan" }));
    expect(onSelect).toHaveBeenCalledWith({
      type: "step",
      workflowId: "wf-parent",
      stepId: "plan",
    });
    wait.unmount();

    mockUseStep(
      stepFixture({ id: "plan", name: "Plan", workflow_id: "wf-parent" })
    );
    vi.mocked(useSteps).mockReturnValue([waitStep]);
    render(
      <StepInspector
        model={model}
        workflowId="wf-parent"
        stepId="plan"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(useSteps).toHaveBeenCalledWith(["wait"], true);
    expect(
      screen
        .getAllByTestId("step-conversation-entry")
        .map((entry) => entry.textContent)
    ).toEqual(["Wait · childrenfork → children"]);
  });

  it("says a wait_children step without a session starts new conversations", () => {
    mockUseStep(
      stepFixture({
        id: "s3",
        step_type: "wait_children",
        config: { version: 1, output_schema: null, session: null },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s3"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByTestId("children-session-section")).toHaveTextContent(
      "Children start new conversations"
    );
  });

  it("says an llm step without route decisions starts new conversations", () => {
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByTestId("step-conversation-section")).toHaveTextContent(
      "every entry starts a new conversation"
    );
  });

  it("leaves outgoing transitions alone when only the name is edited", async () => {
    mockUseStep(stepFixture({ transitions_to: ["s2", "s3"] }));
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByDisplayValue("Plan"), {
      target: { value: "Plan renamed" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));

    await waitFor(() =>
      expect(commands.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({ name: "Plan renamed", transitions_to: null }),
        testProjectScope
      )
    );
  });

  it("sends the outgoing transitions the user edited", async () => {
    mockUseStep(stepFixture({ transitions_to: ["s2", "s3"] }));
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByDisplayValue("s2, s3"), {
      target: { value: "s2" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));

    await waitFor(() =>
      expect(commands.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({ transitions_to: ["s2"] }),
        testProjectScope
      )
    );
  });

  it("updates route config through the config patch", async () => {
    mockUseStep(
      stepFixture({
        id: "s3",
        name: "Ship",
        step_type: "route",
        config: { version: 1, route_config: null },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s3"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.queryByLabelText("Prompt")).not.toBeInTheDocument();
    fireEvent.change(screen.getByLabelText("Route config"), {
      target: { value: '{"rules":[]}' },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await waitFor(() =>
      expect(commands.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({ config: { route_config: { rules: [] } } }),
        testProjectScope
      )
    );
  });

  it("shows and edits structured_inference provider, model, state, and questions", async () => {
    mockUseStep(
      stepFixture({
        id: "s1",
        name: "Classify",
        step_type: "structured_inference",
        config: {
          version: 1,
          provider: "typesafe",
          model: "jev",
          state: { title: "{{ task.title }}" },
          questions: {
            type: "object",
            properties: { label: { type: "string" } },
          },
        },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.getByTestId("structured-state-section")).toHaveTextContent(
      "{{ task.title }}"
    );
    expect(
      screen.getByTestId("structured-questions-section")
    ).toHaveTextContent("label");
    expect(screen.getByText("typesafe")).toBeInTheDocument();
    expect(screen.getByText("jev")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.queryByLabelText("Prompt")).not.toBeInTheDocument();
    expect(screen.getByLabelText("Provider")).toHaveValue("typesafe");
    fireEvent.change(screen.getByLabelText("Questions"), {
      target: { value: '{"type":"object","required":["label"]}' },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await waitFor(() =>
      expect(commands.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({
          config: {
            provider: "typesafe",
            model: "jev",
            state: { title: "{{ task.title }}" },
            questions: { type: "object", required: ["label"] },
          },
        }),
        testProjectScope
      )
    );
  });

  it.each(["claude", "codex", "typesafe", "acp"] as const)(
    "shows and saves the %s step harness",
    async (harness: StepHarness) => {
      mockUseStep(stepFixture({ harness }));
      render(
        <StepInspector
          model={MODEL}
          workflowId="wf-build"
          stepId="s1"
          onSelect={vi.fn()}
          onClose={vi.fn()}
        />
      );

      expect(screen.getByTestId("step-harness-value")).toHaveTextContent(
        harness
      );
      fireEvent.click(screen.getByRole("button", { name: "Edit" }));
      expect(screen.getByLabelText("Step harness")).toHaveValue(harness);
      if (harness === "acp") {
        fireEvent.change(screen.getByLabelText("ACP provider"), {
          target: { value: "gemini-neon" },
        });
        fireEvent.change(screen.getByLabelText("Model"), {
          target: { value: "agent-model" },
        });
      }
      fireEvent.click(screen.getByRole("button", { name: "Save step" }));
      await waitFor(() =>
        expect(commands.updateStep).toHaveBeenCalledWith(
          expect.objectContaining(
            harness === "acp"
              ? {
                  harness,
                  config: expect.objectContaining({
                    agent_config: expect.objectContaining({
                      provider: "gemini-neon",
                      model: "agent-model",
                    }),
                  }),
                }
              : { harness }
          ),
          testProjectScope
        )
      );
    }
  );

  it.each(["claude", "codex"] as const)(
    "clears the ACP provider when switching to %s",
    async (harness) => {
      mockUseStep(
        stepFixture({
          harness: "acp",
          config: {
            version: 1,
            prompt: "Run",
            output_schema: null,
            agents: [],
            skills: [],
            agent_config: createMockAgentConfig({
              provider: "gemini-neon",
              reasoning_effort: "high",
            }),
          },
        })
      );
      render(
        <StepInspector
          model={MODEL}
          workflowId="wf-build"
          stepId="s1"
          onSelect={vi.fn()}
          onClose={vi.fn()}
        />
      );
      fireEvent.click(screen.getByRole("button", { name: "Edit" }));
      expect(screen.getByLabelText("ACP provider")).toHaveValue("gemini-neon");
      fireEvent.change(screen.getByLabelText("Step harness"), {
        target: { value: harness },
      });
      fireEvent.click(screen.getByRole("button", { name: "Save step" }));
      await waitFor(() =>
        expect(commands.updateStep).toHaveBeenCalledWith(
          expect.objectContaining({
            harness,
            config: expect.objectContaining({
              agent_config: expect.objectContaining({
                provider: null,
                reasoning_effort: "high",
              }),
            }),
          }),
          testProjectScope
        )
      );
    }
  );

  function renderInferenceStep(harness: StepHarness, reasoningEffort: string) {
    mockUseStep(
      stepFixture({
        harness,
        config: {
          version: 1,
          prompt: "Run",
          output_schema: null,
          agents: [],
          skills: [],
          agent_config: createMockAgentConfig({
            provider: harness === "acp" ? "gemini-neon" : null,
            reasoning_effort: reasoningEffort,
          }),
        },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
  }

  async function savedAgentConfig() {
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    const { calls } = vi.mocked(commands).updateStep.mock;

    await waitFor(() => {
      expect(calls).toHaveLength(1);
    });

    return calls[0]?.[0].config;
  }

  it.each([
    ["claude", ["", "low", "medium", "high", "xhigh", "max"], "max", "max"],
    ["codex", ["", "low", "medium", "high", "xhigh"], "xhigh", "xhigh"],
    ["acp", ["", "low", "medium", "high", "xhigh"], "", null],
  ] as const)(
    "edits the %s step reasoning effort",
    async (harness, options, selection, saved) => {
      renderInferenceStep(harness, "high");
      const effort = screen.getByLabelText("Reasoning effort");

      expect(effort).toHaveValue("high");
      expect(
        within(effort)
          .getAllByRole("option")
          .map((option) => option.getAttribute("value"))
      ).toEqual(options);

      fireEvent.change(effort, { target: { value: selection } });

      expect(await savedAgentConfig()).toMatchObject({
        agent_config: { reasoning_effort: saved },
      });
    }
  );

  it("drops a reasoning effort the new harness does not accept", async () => {
    renderInferenceStep("claude", "max");

    fireEvent.change(screen.getByLabelText("Step harness"), {
      target: { value: "codex" },
    });

    expect(screen.getByLabelText("Reasoning effort")).toHaveValue("");
    expect(await savedAgentConfig()).toMatchObject({
      agent_config: { reasoning_effort: null },
    });
  });

  it("offers no reasoning effort on TypeSafe steps", () => {
    renderInferenceStep("typesafe", "");

    expect(screen.queryByLabelText("Reasoning effort")).not.toBeInTheDocument();
  });

  it("rejects invalid structured_inference questions without saving", () => {
    mockUseStep(
      stepFixture({
        step_type: "structured_inference",
        config: {
          version: 1,
          provider: "typesafe",
          model: "jev",
          state: "x",
          questions: { type: "object" },
        },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByLabelText("Questions"), {
      target: { value: "{" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    expect(
      screen.getByText("Questions must be a valid JSON object.")
    ).toBeInTheDocument();
    expect(commands.updateStep).not.toHaveBeenCalled();
  });

  it("keeps an invalid route draft for correction", () => {
    mockUseStep(
      stepFixture({
        id: "s3",
        name: "Ship",
        step_type: "route",
        config: { version: 1, route_config: null },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s3"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByLabelText("Route config"), {
      target: { value: "{" },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    expect(screen.getByLabelText("Route config")).toHaveValue("{");
    expect(screen.getByLabelText("Route config")).toHaveAttribute(
      "aria-invalid",
      "true"
    );
    expect(
      screen.getByText("Route config must be valid JSON.")
    ).toBeInTheDocument();
    expect(commands.updateStep).not.toHaveBeenCalled();
  });

  it("closes a draft when the inspected step changes", () => {
    const { rerender } = render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    fireEvent.change(screen.getByLabelText("Name"), {
      target: { value: "Unsaved" },
    });
    mockUseStep(stepFixture({ id: "s2", name: "Execute" }));
    rerender(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s2"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.queryByTestId("step-editor")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.getByLabelText("Name")).toHaveValue("Execute");
  });

  it("hides output schema for human input", () => {
    mockUseStep(stepFixture({ step_type: "human_input", config: null }));
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    expect(screen.queryByText("Output schema")).not.toBeInTheDocument();
  });

  it("keeps the type fixed while editing", async () => {
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(
      screen.queryByRole("combobox", { name: "Type" })
    ).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await waitFor(() => expect(commands.updateStep).toHaveBeenCalled());
    expect(vi.mocked(commands.updateStep).mock.calls[0][0]).not.toHaveProperty(
      "step_type"
    );
  });

  it("edits and displays orchestrator persistence options", async () => {
    mockUseStep(
      stepFixture({
        config: {
          version: 1,
          prompt: null,
          agents: [],
          skills: [],
          agent_config: createMockAgentConfig({ model: null }),
          output_schema: {
            type: "object",
            properties: { answer: { type: "string" } },
          },
        },
        persistence_options: { artifact: { logical_name: "step-result" } },
      })
    );
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );

    expect(screen.getByText("Persistence")).toBeInTheDocument();
    expect(screen.getByText(/step-result/)).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const persistence = screen.getByLabelText("Persistence options");
    fireEvent.change(persistence, {
      target: { value: '{"artifact":{"logical_name":"latest-result"}}' },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));

    await waitFor(() =>
      expect(commands.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({
          persistence_options: { artifact: { logical_name: "latest-result" } },
          clear_persistence_options: false,
        }),
        testProjectScope
      )
    );
  });

  it("walks the topology: clicking the forward transition selects the next step", () => {
    const onSelect = vi.fn();
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={onSelect}
        onClose={vi.fn()}
      />
    );
    fireEvent.click(screen.getByText("Execute"));
    expect(onSelect).toHaveBeenCalledWith({
      type: "step",
      workflowId: "wf-build",
      stepId: "s2",
    });
  });

  it("names the loop-back target step instead of showing its raw id", () => {
    const onSelect = vi.fn();
    // s2 (Execute) loops back to s1 (Plan). The chip must read "Plan", not "s1".
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s2"
        onSelect={onSelect}
        onClose={vi.fn()}
      />
    );
    const loopChip = document.querySelector(
      ".wfd-trans.loop"
    ) as HTMLElement | null;
    expect(loopChip).not.toBeNull();
    expect(loopChip!.textContent).toContain("Plan");
    expect(loopChip!.textContent).not.toContain("s1");
    // and clicking it walks to the named step
    fireEvent.click(loopChip!);
    expect(onSelect).toHaveBeenCalledWith({
      type: "step",
      workflowId: "wf-build",
      stepId: "s1",
    });
  });

  it("renders a close button that invokes onClose", () => {
    const onClose = vi.fn();
    render(
      <StepInspector
        model={MODEL}
        workflowId="wf-build"
        stepId="s1"
        onSelect={vi.fn()}
        onClose={onClose}
      />
    );
    fireEvent.click(screen.getByRole("button", { name: "Close panel" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("renders stop as a run boundary with one explicit continuation", () => {
    mockUseStep(
      stepFixture({
        id: "pause",
        name: "Pause run",
        step_type: "stop",
        config: null,
        transitions_to: ["next"],
      })
    );
    render(
      <StepInspector
        model={STOP_MODEL}
        workflowId="wf-stop"
        stepId="pause"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );

    const root = document.querySelector(".wfd.kindspine");
    expect(root).toHaveClass("k-stop");
    expect(screen.queryByText("Run boundary")).not.toBeInTheDocument();
    expect(screen.queryByText("Terminal step")).not.toBeInTheDocument();
    expect(
      screen.getByText("No prompt — run boundary is not dispatched")
    ).toBeInTheDocument();
    expect(screen.getByText("Continue")).toBeInTheDocument();
  });

  it("renders and edits execute script and required output schema without inference fields", async () => {
    const output_schema = {
      type: "object",
      properties: { result: { type: "number" } },
    };
    const updatedSchema = {
      type: "object",
      properties: { count: { type: "integer" } },
    };
    mockUseStep(
      stepFixture({
        id: "script-step",
        name: "Run script",
        step_type: "execute",
        harness: null,
        config: {
          version: 1,
          script: 'let result = 42; #{"result": result}',
          context: null,
          output_schema,
        },
      })
    );
    render(
      <StepInspector
        model={EXECUTE_MODEL}
        workflowId="wf-execute"
        stepId="script-step"
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );

    expect(document.querySelector(".wfd.kindspine")).toHaveClass("k-execute");
    expect(screen.getByTestId("rhai-script-highlighted")).toHaveTextContent(
      /let result = 42; #\{\s*"result": result\s*\}/
    );
    expect(
      screen.getByTestId("rhai-script-highlighted").querySelector("pre")
    ).toHaveAttribute("data-language", "rhai");
    expect(screen.getByText("Output schema")).toBeInTheDocument();
    expect(screen.queryByText("Prompt")).not.toBeInTheDocument();
    expect(screen.queryByText("Harness")).not.toBeInTheDocument();
    expect(screen.queryByText("Agents")).not.toBeInTheDocument();
    expect(screen.queryByText("Skills")).not.toBeInTheDocument();
    expect(screen.queryByText("Model")).not.toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const updatedScript = '#{"result": 84}';
    fireEvent.change(screen.getByLabelText("Rhai script"), {
      target: { value: updatedScript },
    });
    fireEvent.change(screen.getByLabelText("Output schema"), {
      target: { value: JSON.stringify(updatedSchema) },
    });
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));

    await waitFor(() =>
      expect(commands.updateStep).toHaveBeenCalledWith(
        expect.objectContaining({
          harness: null,
          config: {
            version: 1,
            script: updatedScript,
            context: null,
            output_schema: updatedSchema,
          },
        }),
        testProjectScope
      )
    );
  });
});

/** type guard sanity: selection union compiles. */
const _sel: AtlasSelection = { type: "workflow", workflowId: "x" };
void _sel;

describe("entity UUID chips", () => {
  const workflowId = "12345678-1234-4321-8765-123456789abc";
  const stepId = "abcdef01-1234-4321-8765-123456789abc";
  const model = buildAtlasModel({
    workflows: [makeWorkflow(workflowId, [makeStep(stepId, workflowId, 0)])],
  });

  it("displays the step UUID prefix and copies the full step UUID", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    render(
      <StepInspector
        model={model}
        workflowId={workflowId}
        stepId={stepId}
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    const chip = screen.getByTestId("step-detail-id");
    expect(chip).toHaveTextContent(/^abcdef01$/);
    expect(chip).toHaveAttribute("data-full-id", stepId);
    fireEvent.click(screen.getByRole("button", { name: "Copy full step ID" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(stepId));
  });

  it("displays the workflow UUID prefix and copies the full workflow UUID", async () => {
    const writeText = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: { writeText },
    });
    render(
      <WorkflowInspector
        model={model}
        workflowId={workflowId}
        onSelect={vi.fn()}
        onClose={vi.fn()}
      />
    );
    const chip = screen.getByTestId("workflow-detail-id");
    expect(chip).toHaveTextContent(/^12345678$/);
    expect(chip).toHaveAttribute("data-full-id", workflowId);
    fireEvent.click(
      screen.getByRole("button", { name: "Copy full workflow ID" })
    );
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(workflowId));
  });
  it("retains failed-save prompt drafts through refetch and resets on entity changes", async () => {
    const props = {
      model: MODEL,
      workflowId: "wf-build",
      stepId: "s1",
      onSelect: vi.fn(),
      onClose: vi.fn(),
    };
    const { rerender } = render(<StepInspector {...props} />);
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    const source = "Draft\n{{- task.name -}}";
    fireEvent.change(screen.getByLabelText("Prompt"), {
      target: { value: source },
    });
    vi.mocked(commands.updateStep).mockRejectedValueOnce(
      new Error("Save failed")
    );
    fireEvent.click(screen.getByRole("button", { name: "Save step" }));
    await screen.findByText("Save failed");
    mockUseStep(stepFixture({ goal: "Server refetch" }));
    rerender(<StepInspector {...props} />);
    expect(screen.getByLabelText("Prompt")).toHaveValue(source);
    mockUseStep(
      stepFixture({
        id: "s2",
        name: "Execute",
        goal: "Other step",
      })
    );
    rerender(<StepInspector {...props} stepId="s2" />);
    expect(screen.queryByTestId("step-editor")).not.toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Edit" }));
    expect(screen.getByLabelText("Prompt")).toHaveValue(
      "Plan for {{ task.title }}"
    );
  });
});
