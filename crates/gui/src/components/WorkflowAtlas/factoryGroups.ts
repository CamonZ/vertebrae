import type { PipelineSummary } from "../../bindings";
import {
  factoryNames,
  NO_FACTORY_SCOPE,
  type FactoryFilterValue,
} from "../../utils/workflowFactory";

/** Stable key used to group the explicit `null` factory value. */
const NO_FACTORY_KEY = "__no_factory__";

export interface FactoryGroup {
  name: string;
  scope: FactoryFilterValue;
  /** Workflow ids belonging to this exact factory scope, in project order. */
  workflowIds: string[];
  workflowCount: number;
  workItemCount: number;
  activeCount: number;
}

/** Key for any factory scope; `null` (all factories) has no key. */
export function factoryScopeKey(scope: FactoryFilterValue): string | null {
  if (scope === null) return null;
  return typeof scope === "string" ? scope : NO_FACTORY_KEY;
}

/** Aggregate factories while keeping null factory names in a distinct synthetic group. */
export function buildFactoryGroups(summary: PipelineSummary): FactoryGroup[] {
  const grouped = new Map<string, FactoryGroup>();
  const emptyGroup = (
    name: string,
    scope: FactoryFilterValue
  ): FactoryGroup => ({
    name,
    scope,
    workflowIds: [],
    workflowCount: 0,
    workItemCount: 0,
    activeCount: 0,
  });

  for (const name of factoryNames(summary.workflows)) {
    grouped.set(name, emptyGroup(name, name));
  }
  const noFactoryGroup = summary.workflows.some(
    (workflow) => workflow.factory_name === null
  )
    ? emptyGroup("No Factory", NO_FACTORY_SCOPE)
    : null;

  for (const workflow of summary.workflows) {
    const group =
      workflow.factory_name === null
        ? noFactoryGroup
        : grouped.get(workflow.factory_name);
    if (!group) continue;
    group.workflowIds.push(workflow.id);
    group.workflowCount += 1;
    for (const step of workflow.workflow_steps) {
      group.workItemCount +=
        step.pipeline_counts.epic +
        step.pipeline_counts.ticket +
        step.pipeline_counts.task;
      group.activeCount += step.pipeline_counts.active;
    }
  }

  return noFactoryGroup
    ? [...grouped.values(), noFactoryGroup]
    : [...grouped.values()];
}
