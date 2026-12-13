import { readFileSync } from "node:fs";
import type {
  Artifact,
  ArtifactLinkMetadata,
  PipelineSummary,
  ProjectScope,
  SavedProject,
  Step,
  Task,
} from "../../bindings";
import type { Statechart } from "../Artifacts/statechart";
import type { StatechartLayout } from "../Artifacts/statechartLayout";
import { createMockTask } from "../../test/test-utils";

export const SCOPE_A: ProjectScope = {
  connection_id: "conn-1",
  project_id: "proj-a",
};
export const SCOPE_B: ProjectScope = {
  connection_id: "conn-1",
  project_id: "proj-b",
};
export const SCOPE_C: ProjectScope = {
  connection_id: "conn-1",
  project_id: "proj-c",
};

export const SAVED_PROJECTS: SavedProject[] = [
  { project_id: SCOPE_A.project_id, slug: "alpha", path: "/repo/alpha" },
  { project_id: SCOPE_B.project_id, slug: "beta", path: "/repo/beta" },
  { project_id: SCOPE_C.project_id, slug: "gamma", path: "/repo/gamma" },
];

const statechartDoc = readFileSync(
  "../../docs/agent-context/statecharts-example.md",
  "utf8"
);
const statechartBlocks = [
  ...statechartDoc.matchAll(/```json\n([\s\S]*?)\n```/g),
].map((match) => match.at(1) ?? "");
const baseStatechartMachine = JSON.parse(statechartBlocks.at(0) ?? "{}") as Record<
  string,
  unknown
>;
const statechartMetadata = JSON.parse(
  statechartBlocks.at(1) ?? "{}"
) as ArtifactLinkMetadata;

export const IDS = {
  statechart: "11111111-1111-4111-8111-111111111111",
  flow: "22222222-2222-4222-8222-222222222222",
  document: "33333333-3333-4333-8333-333333333333",
  epic: "44444444-4444-4444-8444-444444444444",
  ticket: "55555555-5555-4555-8555-555555555555",
  task: "66666666-6666-4666-8666-666666666666",
  workflow: "77777777-7777-4777-8777-777777777777",
  step: "88888888-8888-4888-8888-888888888888",
};

export interface ProjectDataset {
  artifacts: Artifact[];
  tasks: Record<string, Task>;
  summary: PipelineSummary;
  step: Step;
}

export function makeStatechartArtifact(
  id: string,
  projectId: string,
  label: string
): Artifact {
  return {
    id,
    project_id: projectId,
    filename: `${label}.statechart.json`,
    logical_name: "statechart",
    created_at: null,
    updated_at: null,
    body: JSON.stringify({ ...baseStatechartMachine, description: label }),
    metadata: statechartMetadata,
  };
}

export function makeFlowArtifact(
  id: string,
  projectId: string,
  label: string
): Artifact {
  return {
    id,
    project_id: projectId,
    filename: `${label}.flow`,
    logical_name: "flow",
    created_at: null,
    updated_at: null,
    body: `flow ${label}`,
    metadata: {
      version: 1,
      content_kind: "flow",
      format: "yaml",
      presentation: "rendered",
      origin: "test",
      extensions: {},
    },
  };
}

export function makeDocArtifact(
  id: string,
  projectId: string,
  title: string,
  heading: string
): Artifact {
  return {
    id,
    project_id: projectId,
    filename: title,
    logical_name: null,
    created_at: null,
    updated_at: null,
    body: `## ${heading}`,
    metadata: {
      version: 1,
      content_kind: "document",
      format: "markdown",
      presentation: "rendered",
      origin: "test",
      extensions: {},
    },
  };
}

export function makeStep(stepName: string): Step {
  return {
    id: IDS.step,
    workflow_id: IDS.workflow,
    name: stepName,
    step_type: "llm_inference",
    config: null,
    transitions_to: [],
    order: 0,
  };
}

export function makeSummary(
  workflowName: string,
  stepName: string
): PipelineSummary {
  return {
    workflows: [
      {
        id: IDS.workflow,
        name: workflowName,
        description: null,
        initial_step_id: IDS.step,
        kanban_column: null,
        factory_name: null,
        is_default: true,
        display_order: 0,
        workflow_steps: [
          {
            id: IDS.step,
            name: stepName,
            workflow_id: IDS.workflow,
            goal: null,
            step_order: 0,
            step_type: "llm_inference",
            transitions_to: [],
            transition_sessions: {},
            task_counts: { epic: 0, ticket: 0, task: 0 },
            pipeline_counts: { epic: 0, ticket: 0, task: 0, active: 0 },
            active_count: 0,
          },
        ],
        transitions: [],
      },
    ],
  };
}

export function buildDataset(projectId: string, label: string): ProjectDataset {
  return {
    artifacts: [
      makeStatechartArtifact(IDS.statechart, projectId, `${label} Statechart`),
      makeFlowArtifact(IDS.flow, projectId, `${label} Flow`),
      makeDocArtifact(IDS.document, projectId, `${label}.md`, `${label} Doc`),
    ],
    tasks: {
      [IDS.epic]: createMockTask({
        id: IDS.epic,
        title: `${label} Epic`,
        level: "epic",
      }),
      [IDS.ticket]: createMockTask({
        id: IDS.ticket,
        title: `${label} Ticket`,
        level: "ticket",
      }),
      [IDS.task]: createMockTask({
        id: IDS.task,
        title: `${label} Task`,
        level: "task",
      }),
    },
    summary: makeSummary(`${label} Workflow`, `${label} Step`),
    step: makeStep(`${label} Step`),
  };
}

export function pathToProjectId(path: string | null): string | null {
  if (path === "/repo/alpha") return "proj-a";
  if (path === "/repo/beta") return "proj-b";
  if (path === "/repo/gamma") return "proj-c";
  return null;
}

export function datasetFor(
  datasets: Partial<Record<string, ProjectDataset>>,
  scope: ProjectScope | null
): ProjectDataset | undefined {
  return scope ? datasets[scope.project_id] : undefined;
}

export interface ScopeModelAction {
  kind:
    | "selectProject"
    | "switchConversation"
    | "openArtifact"
    | "resolvePresentation"
    | "resolveDetail";
  project: "proj-a" | "proj-b" | "proj-c";
  conversation:
    | "/repo/alpha"
    | "/repo/beta"
    | "/repo/gamma"
    | "/repo/unknown"
    | null;
  requestIndex: number;
}

export const ADVERSARIAL_PREFIX: ScopeModelAction[] = [
  { kind: "openArtifact", project: "proj-b", conversation: "/repo/alpha", requestIndex: 0 },
  { kind: "switchConversation", project: "proj-b", conversation: "/repo/beta", requestIndex: 0 },
  { kind: "openArtifact", project: "proj-b", conversation: "/repo/beta", requestIndex: 0 },
  { kind: "resolvePresentation", project: "proj-b", conversation: "/repo/beta", requestIndex: 1 },
  { kind: "resolvePresentation", project: "proj-b", conversation: "/repo/beta", requestIndex: 0 },
  { kind: "resolveDetail", project: "proj-b", conversation: "/repo/beta", requestIndex: 1 },
  { kind: "resolveDetail", project: "proj-b", conversation: "/repo/beta", requestIndex: 0 },
  { kind: "selectProject", project: "proj-c", conversation: "/repo/beta", requestIndex: 0 },
  { kind: "switchConversation", project: "proj-c", conversation: null, requestIndex: 0 },
];

export function stubLayoutFor(machine: Statechart): Promise<StatechartLayout> {
  return Promise.resolve({
    width: 500,
    height: 400,
    states: machine.nodes.map((node, index) => ({
      ...node,
      x: 10,
      y: index * 80,
      width: 210,
      height: 72,
      region: false,
    })),
    transitions: [],
    initials: [],
  });
}
