import type { CreateWorkflowOptions, PipelineWorkflow, UpdateWorkflowOptions } from "../../bindings";
import type { FactoryFilterValue } from "../../utils/workflowFactory";

export interface WorkflowFields {
  name: string;
  description: string;
  factoryName: string;
  kanbanColumn: string;
  order: number;
  isDefault: boolean;
}

export type WorkflowPatch = Partial<WorkflowFields>;

const optional = (value: string): string | null => value.trim() || null;

export function fieldsOf(workflow: PipelineWorkflow): WorkflowFields {
  return {
    name: workflow.name,
    description: workflow.description ?? "",
    factoryName: workflow.factory_name ?? "",
    kanbanColumn: workflow.kanban_column ?? "",
    order: workflow.display_order,
    isDefault: workflow.is_default,
  };
}

export function nextWorkflowOrder(workflows: readonly Pick<PipelineWorkflow, "display_order">[]): number {
  return workflows.reduce((next, workflow) => Math.max(next, workflow.display_order + 1), 0);
}

export function draftFactoryName(filter: FactoryFilterValue): string | null {
  return typeof filter === "string" ? filter : null;
}

export function newWorkflowFields(workflows: readonly PipelineWorkflow[], factoryName: string | null): WorkflowFields {
  return {
    name: "",
    description: "",
    factoryName: factoryName ?? "",
    kanbanColumn: "",
    order: nextWorkflowOrder(workflows),
    isDefault: false,
  };
}

export function canCreateWorkflow(fields: WorkflowFields): boolean {
  return fields.name.trim() !== "";
}

export function isWorkflowDraftTouched(fields: WorkflowFields, initial: WorkflowFields): boolean {
  return (Object.keys(fields) as (keyof WorkflowFields)[]).some((key) => fields[key] !== initial[key]);
}

export function createWorkflowOptions(fields: WorkflowFields): CreateWorkflowOptions {
  return {
    name: fields.name.trim(),
    description: optional(fields.description),
    order: fields.order,
    is_default: fields.isDefault,
    kanban_column: optional(fields.kanbanColumn),
    factory_name: optional(fields.factoryName),
  };
}

function optionalEdit(value: string | undefined): { value: string | null; clear: boolean } {
  if (value === undefined) return { value: null, clear: false };

  const trimmed = optional(value);
  return { value: trimmed, clear: trimmed === null };
}

export function workflowUpdate(workflowId: string, patch: WorkflowPatch): UpdateWorkflowOptions {
  const description = optionalEdit(patch.description);
  const kanbanColumn = optionalEdit(patch.kanbanColumn);
  const factoryName = optionalEdit(patch.factoryName);

  return {
    workflow_id: workflowId,
    name: patch.name?.trim() ?? null,
    description: description.value,
    clear_description: description.clear,
    order: patch.order ?? null,
    is_default: patch.isDefault ?? null,
    kanban_column: kanbanColumn.value,
    clear_kanban_column: kanbanColumn.clear,
    factory_name: factoryName.value,
    clear_factory_name: factoryName.clear,
  };
}

export function parseWorkflowOrder(input: string): number | null {
  const trimmed = input.trim();
  if (!/^-?\d+$/.test(trimmed)) return null;

  const order = Number(trimmed);
  return Number.isSafeInteger(order) && Math.abs(order) <= 2_147_483_647 ? order : null;
}
