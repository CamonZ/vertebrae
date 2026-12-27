import { useEffect } from "react";
import { skipToken, useQuery } from "@tanstack/react-query";
import {
  commands,
  events,
  type PipelineStep,
  type PipelineSummary,
  type PipelineWorkflow,
  type ProjectScope,
} from "../bindings";
import { errorMessage, queryClient, queryKeys, unwrapCommand } from "../query";
import { markListChanged, readListSnapshot } from "../query/listSnapshot";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";
import { retainedProject } from "../query/retainedProject";
import {
  getConnectionGeneration,
  useConnectionGeneration,
} from "../stores/projectSelection";
import {
  reducePipelineSummary,
  type PipelineSummaryAction,
} from "./pipelineSummaryReducer";

/** Fetches per summary query before an overlapping event stream is accepted. */
export const MAX_SUMMARY_FETCH_ATTEMPTS = 3;

const noteSummaryChange = (scope: ProjectScope) => {
  markListChanged(queryKeys.pipelineSummary(scope));
};

export function usePipelineSummary(
  target: ProjectTarget = SELECTED_PROJECT_TARGET,
) {
  const { scope: viewScope, canQuery, isLoadingTarget } =
    useProjectQueryTarget(target);
  const enabled = canQuery && viewScope !== null;

  const query = useQuery({
    queryKey: queryKeys.pipelineSummary(viewScope),
    queryFn: enabled
      ? ({ signal }) =>
          readListSnapshot(
            queryKeys.pipelineSummary(viewScope),
            signal,
            () => unwrapCommand(commands.getPipelineSummary(viewScope)),
            MAX_SUMMARY_FETCH_ATTEMPTS,
          )
      : skipToken,
  });
  const refetch = query.refetch;

  return {
    summary: enabled ? (query.data ?? null) : null,
    isLoading: isLoadingTarget || (enabled && query.isLoading),
    error: enabled && query.error ? errorMessage(query.error) : null,
    refetch: () => {
      if (enabled) void refetch();
    },
  };
}

/**
 * Keeps the cached pipeline summary in step with realtime events. Mounted once
 * in `GlobalListeners`: the summary is cached with an infinite stale time, so
 * events must reach it while no Atlas surface is mounted, or returning to the
 * Atlas would show the summary as it was when the Atlas was left.
 */
export function usePipelineSummarySync() {
  const connection = useConnectionGeneration();
  useEffect(() => {
    let cancelled = false;
    const isStale = () => cancelled || connection !== getConnectionGeneration();
    const dispatch = (
      payload: { scope: ProjectScope },
      action: PipelineSummaryAction,
    ) => {
      if (isStale()) return;
      const scope = retainedProject(payload);
      if (!scope) return;
      const queryKey = queryKeys.pipelineSummary(scope);
      const current = queryClient.getQueryData<PipelineSummary>(queryKey);
      // A read in flight may predate this event, even one that changes nothing
      // here because the cached summary is missing the step it belongs to.
      noteSummaryChange(scope);
      if (!current) return;
      const next = reducePipelineSummary(current, action);
      if (next !== current) queryClient.setQueryData<PipelineSummary>(queryKey, next);
    };
    const invalidateSummary = (scope: ProjectScope) => {
      if (isStale() || !retainedProject({ scope })) return;
      const queryKey = queryKeys.pipelineSummary(scope);
      noteSummaryChange(scope);
      void queryClient.invalidateQueries({ queryKey, exact: true });
    };
    const unlistenPromises = [
      events.taskChangedEvent.listen(({ payload }) => {
        const { change_type, task } = payload;
        if (change_type === "Created" && task) {
          dispatch(payload, { domain: "task", type: "created", task });
        } else if (change_type === "Updated" && task && payload.previous) {
          const { previous } = payload;
          if (previous.archived === undefined && previous.level === undefined) return;
          if (previous.current_step_id !== undefined) {
            invalidateSummary(payload.scope);
          } else {
            dispatch(payload, { domain: "task", type: "updated", event: payload });
          }
        } else if (change_type === "Deleted") {
          dispatch(payload, { domain: "task", type: "deleted", event: payload });
        }
      }),
      events.taskStepChangedEvent.listen(({ payload }) => {
        dispatch(payload, { domain: "task", type: "step_changed", event: payload });
      }),
      events.taskRunStepChangedEvent.listen(({ payload }) => {
        dispatch(payload, { domain: "task", type: "run_step_changed", event: payload });
      }),
      events.stepChangedEvent.listen(({ payload }) => {
        const { change_type, step, step_id, workflow_id } = payload;
        if ((change_type === "Created" || change_type === "Updated") && step) {
          dispatch(payload, {
            domain: "topology",
            type: change_type === "Created" ? "step_created" : "step_updated",
            step,
          });
        } else if (change_type === "Deleted") {
          dispatch(payload, {
            domain: "topology",
            type: "step_deleted",
            stepId: step_id,
            workflowId: workflow_id,
          });
        }
      }),
      events.stepTransitionChangedEvent.listen(({ payload }) => {
        const { change_type } = payload;
        if (change_type === "Created" || change_type === "Updated") {
          dispatch(payload, { domain: "transition", type: "step_upserted", event: payload });
        } else {
          dispatch(payload, { domain: "transition", type: "step_deleted", event: payload });
        }
      }),
      events.workflowChangedEvent.listen(({ payload }) => {
        const { change_type, workflow, workflow_id } = payload;
        if ((change_type === "Created" || change_type === "Updated") && workflow) {
          dispatch(payload, {
            domain: "topology",
            type: change_type === "Created" ? "workflow_created" : "workflow_updated",
            workflow,
          });
        } else if (change_type === "Deleted") {
          dispatch(payload, {
            domain: "topology",
            type: "workflow_deleted",
            workflowId: workflow_id,
          });
        }
      }),
      events.workflowTransitionChangedEvent.listen(({ payload }) => {
        const { change_type } = payload;
        if (change_type === "Created") {
          dispatch(payload, { domain: "transition", type: "workflow_created", event: payload });
        } else {
          dispatch(payload, { domain: "transition", type: "workflow_deleted", event: payload });
        }
      }),
    ];

    return () => {
      cancelled = true;
      for (const promise of unlistenPromises) {
        void promise.then((unlisten) => {
          unlisten();
        }).catch(() => undefined);
      }
    };
  }, [connection]);
}

export type { PipelineSummary, PipelineWorkflow, PipelineStep };
