import { useUIStore } from "../../stores/uiStore";
import { describe, expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ProjectScope, SavedProject } from "../../bindings";
import {
  loadingProjectTarget,
  projectTargetForScope,
  sameProjectTarget,
  SELECTED_PROJECT_TARGET,
  targetsSelectedProject,
  UNAVAILABLE_PROJECT_TARGET,
  type ProjectTarget,
} from "../../query/projectTarget";
import { resolveConversationProjectScope } from "../../query/savedProjects";
import { PROJECT_ARTIFACT_SOURCE } from "../../query/artifactSource";
import { type EntityArtifactSelection, type EntityPanelSelection } from "../../stores/panels";

const KNOWN_PATHS = [
  "/repo/alpha",
  "/repo/beta",
  "/repo/gamma",
  "/repo/unregistered",
] as const;

interface PanelModelState {
  selection: EntityPanelSelection | null;
  artifact: EntityArtifactSelection | null;
}

type PanelOp =
  | "openTask"
  | "openWorkflow"
  | "openStep"
  | "openArtifact"
  | "close"
  | "closeArtifact"
  | "reset";

function normalizeOraclePath(path: string | null | undefined): string | null {
  if (!path) return null;
  const trimmed = path.trim();
  if (!trimmed) return null;
  const stripped = trimmed.replace(/[\\/]+$/, "");
  return stripped || trimmed;
}

function buildSavedProjects(
  flags: { alpha: boolean; beta: boolean; gamma: boolean },
  status: "pending" | "success" | "error"
): SavedProject[] | undefined {
  if (status !== "success") return undefined;

  const entries: [boolean, SavedProject][] = [
    [flags.alpha, { project_id: "proj-alpha", slug: "alpha", path: "/repo/alpha" }],
    [flags.beta, { project_id: "proj-beta", slug: "beta", path: "/repo/beta/" }],
    [flags.gamma, { project_id: "proj-gamma", slug: "gamma", path: "/repo/gamma" }],
  ];

  return entries.filter(([enabled]) => enabled).map(([, project]) => project);
}

function expectedScopeResolution(input: {
  rawPath: string | null | undefined;
  connectionId: string | null;
  savedProjects: SavedProject[] | undefined;
  status: "pending" | "success" | "error";
  cachedProjectId: string | null | undefined;
}): ProjectTarget {
  const normalized = normalizeOraclePath(input.rawPath);
  if (!normalized || !input.connectionId) return UNAVAILABLE_PROJECT_TARGET;

  const fromSaved =
    input.savedProjects?.find(
      (project) => normalizeOraclePath(project.path) === normalized
    )?.project_id ?? null;
  const resolvedId = fromSaved ?? input.cachedProjectId ?? null;

  if (resolvedId) {
    return projectTargetForScope({
      connection_id: input.connectionId,
      project_id: resolvedId,
    });
  }

  return input.status === "pending"
    ? loadingProjectTarget(normalized)
    : UNAVAILABLE_PROJECT_TARGET;
}

const PANEL_HANDLERS: Record<
  PanelOp,
  (model: PanelModelState, id: string, target: ProjectTarget) => PanelModelState
> = {
  openTask: (model, id, target) => {
    useUIStore.getState().openTask(id, target);
    const keepArtifact =
      model.selection?.type === "task" &&
      model.selection.taskId === id &&
      sameProjectTarget(model.selection.target, target) &&
      model.artifact !== null &&
      sameProjectTarget(model.artifact.target, target);
    return {
      selection: { type: "task", taskId: id, target },
      artifact: keepArtifact ? model.artifact : null,
    };
  },
  openWorkflow: (_model, id, target) => {
    useUIStore.getState().openWorkflow(id, target);
    return {
      selection: { type: "workflow", workflowId: id, target },
      artifact: null,
    };
  },
  openStep: (_model, id, target) => {
    useUIStore.getState().openStep(id, null, target);
    return {
      selection: { type: "step", stepId: id, workflowId: null, target },
      artifact: null,
    };
  },
  openArtifact: (model, id, target) => {
    useUIStore.getState().openArtifact(id, target);
    const keepTask =
      model.selection?.type === "task" &&
      sameProjectTarget(model.selection.target, target);
    return {
      selection: keepTask ? model.selection : null,
      artifact: { kind: "file", id, source: PROJECT_ARTIFACT_SOURCE, target },
    };
  },
  close: (model) => {
    useUIStore.getState().close();
    return { ...model, selection: null };
  },
  closeArtifact: (model) => {
    useUIStore.getState().closeArtifact();
    return { ...model, artifact: null };
  },
  reset: () => {
    useUIStore.getState().resetEntityPanel();
    return { selection: null, artifact: null };
  },
};

function assertPanelInvariants(model: PanelModelState) {
  const current = useUIStore.getState();

  expect(current.project.selection).toEqual(model.selection);
  expect(current.project.artifact).toEqual(model.artifact);

  if (current.project.selection?.type === "task" && current.project.artifact !== null) {
    expect(
      sameProjectTarget(current.project.selection.target, current.project.artifact.target)
    ).toBe(true);
  }

  if (current.project.selection?.target.kind === "project") {
    const projectScope: ProjectScope = current.project.selection.target.scope;
    expect(projectScope.connection_id.length).toBeGreaterThan(0);
    expect(projectScope.project_id.length).toBeGreaterThan(0);
  }
}

describe("vtbEntityScope properties", () => {
  it("oracle: resolveConversationProjectScope matches independent path and status specification", () => {
    hegel.test(
      (tc) => {
        const connectionId = tc.draw(
          gs.sampledFrom(["conn-1", "conn-2", null] as const)
        );
        const rawPath = tc.draw(
          gs.sampledFrom([
            ...KNOWN_PATHS,
            "/repo/alpha/",
            "/repo/beta///",
            "  /repo/gamma  ",
            "",
            "   ",
            null,
            undefined,
          ] as const)
        );
        const flags = {
          alpha: tc.draw(gs.booleans()),
          beta: tc.draw(gs.booleans()),
          gamma: tc.draw(gs.booleans()),
        };
        const status = tc.draw(
          gs.sampledFrom(["pending", "success", "error"] as const)
        );
        const cachedProjectId = tc.draw(
          gs.sampledFrom(["proj-cached", null, undefined] as const)
        );
        const savedProjects = buildSavedProjects(flags, status);

        const actual = resolveConversationProjectScope({
          projectPath: rawPath,
          connectionId,
          savedProjects,
          savedProjectsStatus: status,
          cachedProjectId,
        });

        expect(actual).toEqual(
          expectedScopeResolution({
            rawPath,
            connectionId,
            savedProjects,
            status,
            cachedProjectId,
          })
        );
      },
      { testCases: 120 }
    );
  });

  it("model: entityPanelStore isolates task and artifact selections across targets even with identical IDs", () => {
    hegel.test(
      (tc) => {
        const targets: ProjectTarget[] = [
          SELECTED_PROJECT_TARGET,
          UNAVAILABLE_PROJECT_TARGET,
          loadingProjectTarget("/repo/alpha"),
          projectTargetForScope({ connection_id: "conn-1", project_id: "proj-a" }),
          projectTargetForScope({ connection_id: "conn-1", project_id: "proj-b" }),
          projectTargetForScope({ connection_id: "conn-2", project_id: "proj-a" }),
        ];
        const actions = tc.draw(
          gs.arrays(
            gs.record({
              op: gs.sampledFrom([
                "openTask",
                "openWorkflow",
                "openStep",
                "openArtifact",
                "close",
                "closeArtifact",
                "reset",
              ] as const),
              id: gs.sampledFrom(["same-id", "other-id"] as const),
              targetIndex: gs.integers({ minValue: 0, maxValue: targets.length - 1 }),
            }),
            { minSize: 1, maxSize: 30 }
          )
        );

        useUIStore.getState().resetEntityPanel();
        let model: PanelModelState = { selection: null, artifact: null };

        for (const action of actions) {
          const target = targets.at(action.targetIndex) ?? SELECTED_PROJECT_TARGET;
          model = PANEL_HANDLERS[action.op](model, action.id, target);
          assertPanelInvariants(model);
        }
      },
      { testCases: 100 }
    );
  });

  it("property: targetsSelectedProject only matches selected or identical project scope", () => {
    hegel.test(
      (tc) => {
        const selected = tc.draw(
          gs.sampledFrom([
            { connection_id: "conn-1", project_id: "proj-a" },
            { connection_id: "conn-1", project_id: "proj-b" },
            null,
          ] as const)
        );
        const target = tc.draw(
          gs.sampledFrom<ProjectTarget>([
            SELECTED_PROJECT_TARGET,
            UNAVAILABLE_PROJECT_TARGET,
            loadingProjectTarget("/repo/alpha"),
            projectTargetForScope({ connection_id: "conn-1", project_id: "proj-a" }),
            projectTargetForScope({ connection_id: "conn-1", project_id: "proj-b" }),
            projectTargetForScope({ connection_id: "conn-2", project_id: "proj-a" }),
          ])
        );

        const expected =
          target.kind === "selected" ||
          (target.kind === "project" &&
            selected !== null &&
            target.scope.connection_id === selected.connection_id &&
            target.scope.project_id === selected.project_id);

        expect(targetsSelectedProject(target, selected)).toBe(expected);
      },
      { testCases: 60 }
    );
  });
});
