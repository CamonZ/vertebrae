import { useRetainedEventListener } from "./useRetainedEventListener";
import type { ProjectScope } from "../bindings";
import {
  type WorkflowTransitionDetails,
  type WorkflowTransitionChangedEvent,
} from "../bindings";
import {
  queryClient,
  queryKeys,
  removeWorkflowTransitionFromQueryCache,
  upsertWorkflowTransitionInQueryCache,
} from "../query";

function workflowName(
  generation: ProjectScope | null,
  workflowId: string
): string | null {
  const workflows = queryClient.getQueryData<
    Array<{ id: string; name: string }>
  >(queryKeys.workflows.list(generation));
  return (
    workflows?.find((workflow) => workflow.id === workflowId)?.name ?? null
  );
}

function transitionFromEvent(
  event: WorkflowTransitionChangedEvent,
  generation: ProjectScope | null
): WorkflowTransitionDetails | null {
  if (!event.from_workflow_id || !event.to_workflow_id) return null;
  return {
    id: event.transition_id,
    from_workflow_id: event.from_workflow_id,
    from_workflow_name:
      workflowName(generation, event.from_workflow_id) ??
      event.from_workflow_id,
    to_workflow_id: event.to_workflow_id,
    to_workflow_name:
      workflowName(generation, event.to_workflow_id) ?? event.to_workflow_id,
    label: event.label ?? "",
    target_step_id: event.target_step_id,
  };
}

export function useWorkflowTransitionChangeListener({
  enabled = true,
}: { enabled?: boolean } = {}) {
  useRetainedEventListener(
    "workflowTransitionChangedEvent",
    (payload) => {
      const { scope } = payload;
      if (payload.change_type === "Deleted") {
        removeWorkflowTransitionFromQueryCache(payload.transition_id, scope);
        return;
      }
      const transition = transitionFromEvent(payload, scope);
      if (transition) upsertWorkflowTransitionInQueryCache(transition, scope);
    },
    enabled
  );
}
