import { matchesFactory, type FactoryFilterValue, type FactoryWorkflow } from "../utils/workflowFactory";
import { CLOSED_SELECTION, isWorkflowEntity, type EntityPanelSelection, type EntityPanelState } from "./panels";

export interface FactoryScopeState {
  factoryName: FactoryFilterValue;
  lastFactoryName: FactoryFilterValue;
}

export const EMPTY_FACTORY_SCOPE: FactoryScopeState = { factoryName: null, lastFactoryName: null };

function isOutsideFactory(
  selection: EntityPanelSelection | null,
  factoryName: FactoryFilterValue,
  workflows: readonly FactoryWorkflow[]
): boolean {
  if (!isWorkflowEntity(selection) || !selection.workflowId) return false;

  const selected = workflows.find((workflow) => workflow.id === selection.workflowId);

  return selected !== undefined && !matchesFactory(selected.factory_name, factoryName);
}

export function factoryShown(state: FactoryScopeState, factoryName: FactoryFilterValue): FactoryScopeState {
  return { factoryName, lastFactoryName: factoryName ?? state.lastFactoryName };
}

export function factoryOpened(
  state: FactoryScopeState & EntityPanelState,
  factoryName: FactoryFilterValue,
  workflows: readonly FactoryWorkflow[]
): Partial<FactoryScopeState & EntityPanelState> {
  return {
    ...factoryShown(state, factoryName),
    ...(isOutsideFactory(state.selection, factoryName, workflows) && CLOSED_SELECTION),
  };
}
