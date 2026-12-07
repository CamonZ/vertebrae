import { describe, expect, it } from "vitest";
import type { TaskFilterOptions } from "../bindings";
import { normalizeTaskFilter, queryKeys } from "./queryKeys";

const scope = { connection_id: "account", project_id: "project-a" };
const project = ["project", "account", "project-a"];

describe("queryKeys", () => {
  it("canonicalizes null and all-null task filters", () => {
    const emptyFilter: TaskFilterOptions = {
      step_names: null,
      levels: null,
      tags: null,
      root_only: null,
      children_of: null,
      search: null,
      workflow_id: null,
      step_id: null,
    };

    expect(normalizeTaskFilter(undefined)).toBeNull();
    expect(normalizeTaskFilter(emptyFilter)).toBeNull();
    expect(queryKeys.tasks.list(scope, emptyFilter)).toEqual(
      queryKeys.tasks.list(scope, null)
    );
  });

  it("keeps non-empty task filters distinct", () => {
    const filter: TaskFilterOptions = {
      levels: ["ticket"],
      search: null,
      step_names: null,
      tags: null,
      root_only: null,
      children_of: null,
      workflow_id: null,
      step_id: null,
    };

    expect(queryKeys.tasks.list(scope, filter)).not.toEqual(
      queryKeys.tasks.list(scope, null)
    );
  });

  it("builds project-scoped task keys", () => {
    const filter: TaskFilterOptions = {
      levels: ["ticket"],
      search: "query",
      step_names: null,
      tags: null,
      root_only: null,
      children_of: null,
      workflow_id: null,
      step_id: null,
    };

    expect(queryKeys.connection("account")).toEqual(["project", "account"]);
    expect(queryKeys.project(scope)).toEqual(project);
    expect(queryKeys.tasks.all(scope)).toEqual([...project, "tasks"]);
    expect(queryKeys.tasks.lists(scope)).toEqual([...project, "tasks", "list"]);
    expect(queryKeys.tasks.list(scope, filter)).toEqual([
      ...project,
      "tasks",
      "list",
      filter,
    ]);
    expect(queryKeys.tasks.ready(scope)).toEqual([
      ...project,
      "tasks",
      "ready",
    ]);
    expect(queryKeys.tasks.details(scope)).toEqual([
      ...project,
      "tasks",
      "detail",
    ]);
    expect(queryKeys.tasks.detail(scope, "task-1")).toEqual([
      ...project,
      "tasks",
      "detail",
      "task-1",
    ]);
  });

  it("builds project-scoped workflow keys", () => {
    expect(queryKeys.workflows.all(scope)).toEqual([...project, "workflows"]);
    expect(queryKeys.workflows.list(scope)).toEqual([
      ...project,
      "workflows",
      "list",
    ]);
    expect(queryKeys.workflows.details(scope)).toEqual([
      ...project,
      "workflows",
      "detail",
    ]);
    expect(queryKeys.workflows.detail(scope, "workflow-1")).toEqual([
      ...project,
      "workflows",
      "detail",
      "workflow-1",
    ]);
  });

  it("builds project- and task-scoped artifact keys", () => {
    expect(queryKeys.artifacts.all(scope)).toEqual([...project, "artifacts"]);
    expect(queryKeys.artifacts.project(scope)).toEqual([
      ...project,
      "artifacts",
      "project",
    ]);
    expect(queryKeys.artifacts.task(scope, "task-1")).toEqual([
      ...project,
      "artifacts",
      "task",
      "task-1",
    ]);
  });

  it("builds project-scoped execution keys", () => {
    expect(queryKeys.executions.all(scope)).toEqual([...project, "executions"]);
    expect(queryKeys.executions.byTask(scope, "task-1")).toEqual([
      ...project,
      "executions",
      "byTask",
      "task-1",
    ]);
    expect(queryKeys.executions.byRun(scope, "run-1")).toEqual([
      ...project,
      "executions",
      "byRun",
      "run-1",
    ]);
  });

  it("builds project-scoped step and workflow transition keys", () => {
    expect(queryKeys.steps.byId(scope, "step-1")).toEqual([
      ...project,
      "steps",
      "byId",
      "step-1",
    ]);
    expect(queryKeys.workflowTransitions.list(scope)).toEqual([
      ...project,
      "workflowTransitions",
      "list",
    ]);
    expect(queryKeys.pipelineSummary(scope)).toEqual([
      ...project,
      "pipelineSummary",
    ]);
  });
});
