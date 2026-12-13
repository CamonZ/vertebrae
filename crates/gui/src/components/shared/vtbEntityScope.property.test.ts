import { describe, expect, it } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ProjectScope, SavedProject } from "../../bindings";
import {
  resolveConversationProjectScope,
  type ConversationProjectScopeResolution,
} from "../../query/savedProjects";
import {
  SELECTED_ENTITY_SCOPE,
  UNAVAILABLE_ENTITY_SCOPE,
  sameEntityPanelScope,
  selectionEntityScope,
  useEntityPanelStore,
  type EntityPanelScope,
  type EntityPanelSelection,
} from "../../stores/entityPanelStore";

const KNOWN_PATHS = [
  "/repo/alpha",
  "/repo/beta",
  "/repo/gamma",
  "/repo/unregistered",
] as const;

interface PanelModelState {
  selection: EntityPanelSelection | null;
  artifactId: string | null;
  artifactScope: EntityPanelScope;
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
}): ConversationProjectScopeResolution {
  const normalized = normalizeOraclePath(input.rawPath);
  if (!normalized || !input.connectionId) return { kind: "unavailable" };

  const fromSaved =
    input.savedProjects?.find(
      (project) => normalizeOraclePath(project.path) === normalized
    )?.project_id ?? null;
  const resolvedId = fromSaved ?? input.cachedProjectId ?? null;

  if (resolvedId) {
    return {
      kind: "project",
      scope: { connection_id: input.connectionId, project_id: resolvedId },
    };
  }

  return input.status === "pending"
    ? { kind: "loading" }
    : { kind: "unavailable" };
}

function scopedSelection<T extends object>(
  base: T,
  scope: EntityPanelScope
): T & { scope?: EntityPanelScope } {
  return scope.kind === "selected" ? base : { ...base, scope };
}

const PANEL_HANDLERS: Record<
  PanelOp,
  (model: PanelModelState, id: string, scope: EntityPanelScope) => PanelModelState
> = {
  openTask: (model, id, scope) => {
    useEntityPanelStore.getState().openTask(id, scope);
    const keepArtifact =
      model.selection?.type === "task" &&
      model.selection.taskId === id &&
      sameEntityPanelScope(selectionEntityScope(model.selection), scope) &&
      sameEntityPanelScope(model.artifactScope, scope);
    return {
      selection: scopedSelection({ type: "task" as const, taskId: id }, scope),
      artifactId: keepArtifact ? model.artifactId : null,
      artifactScope: keepArtifact ? model.artifactScope : SELECTED_ENTITY_SCOPE,
    };
  },
  openWorkflow: (_model, id, scope) => {
    useEntityPanelStore.getState().openWorkflow(id, scope);
    return {
      selection: scopedSelection(
        { type: "workflow" as const, workflowId: id },
        scope
      ),
      artifactId: null,
      artifactScope: SELECTED_ENTITY_SCOPE,
    };
  },
  openStep: (_model, id, scope) => {
    useEntityPanelStore.getState().openStep(id, null, scope);
    return {
      selection: scopedSelection(
        { type: "step" as const, stepId: id, workflowId: null },
        scope
      ),
      artifactId: null,
      artifactScope: SELECTED_ENTITY_SCOPE,
    };
  },
  openArtifact: (model, id, scope) => {
    useEntityPanelStore.getState().openArtifact(id, scope);
    const keepTask =
      model.selection?.type === "task" &&
      sameEntityPanelScope(selectionEntityScope(model.selection), scope);
    return {
      selection: keepTask ? model.selection : null,
      artifactId: id,
      artifactScope: scope,
    };
  },
  close: (model) => {
    useEntityPanelStore.getState().close();
    return { ...model, selection: null };
  },
  closeArtifact: (model) => {
    useEntityPanelStore.getState().closeArtifact();
    return { ...model, artifactId: null, artifactScope: SELECTED_ENTITY_SCOPE };
  },
  reset: () => {
    useEntityPanelStore.getState().reset();
    return {
      selection: null,
      artifactId: null,
      artifactScope: SELECTED_ENTITY_SCOPE,
    };
  },
};

function assertPanelInvariants(model: PanelModelState) {
  const current = useEntityPanelStore.getState();

  expect(current.selection).toEqual(model.selection);
  expect(current.artifactId).toBe(model.artifactId);
  expect(current.artifactScope).toEqual(model.artifactScope);

  if (current.selection?.type === "task" && current.artifactId !== null) {
    expect(
      sameEntityPanelScope(
        selectionEntityScope(current.selection),
        current.artifactScope
      )
    ).toBe(true);
  }

  if (
    current.selection &&
    selectionEntityScope(current.selection).kind === "selected"
  ) {
    expect("scope" in current.selection).toBe(false);
  }

  if (current.selection?.scope?.kind === "project") {
    const projectScope: ProjectScope = current.selection.scope.scope;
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

  it("model: entityPanelStore isolates task and artifact selections across scopes even with identical IDs", () => {
    hegel.test(
      (tc) => {
        const scopes: EntityPanelScope[] = [
          SELECTED_ENTITY_SCOPE,
          UNAVAILABLE_ENTITY_SCOPE,
          { kind: "project", scope: { connection_id: "conn-1", project_id: "proj-a" } },
          { kind: "project", scope: { connection_id: "conn-1", project_id: "proj-b" } },
          { kind: "project", scope: { connection_id: "conn-2", project_id: "proj-a" } },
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
              scopeIndex: gs.integers({ minValue: 0, maxValue: scopes.length - 1 }),
            }),
            { minSize: 1, maxSize: 30 }
          )
        );

        useEntityPanelStore.getState().reset();
        let model: PanelModelState = {
          selection: null,
          artifactId: null,
          artifactScope: SELECTED_ENTITY_SCOPE,
        };

        for (const action of actions) {
          const scope = scopes.at(action.scopeIndex) ?? SELECTED_ENTITY_SCOPE;
          model = PANEL_HANDLERS[action.op](model, action.id, scope);
          assertPanelInvariants(model);
        }
      },
      { testCases: 100 }
    );
  });
});
