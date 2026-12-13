import {
  getConnectionGeneration,
  useConnectionGeneration,
} from "../stores/projectSelection";
import {
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../query/projectTarget";
import { readListSnapshot, markListChanged } from "../query/listSnapshot";
import { retainedProject } from "../query/retainedProject";
import type { ProjectScope } from "../bindings";
import { useEffect } from "react";
import { skipToken, useQuery } from "@tanstack/react-query";
import {
  commands,
  events,
  type PipelineSummary,
  type PipelineWorkflow,
  type PipelineStep,
} from "../bindings";
import { errorMessage, queryClient, queryKeys, unwrapCommand } from "../query";
import {
  applyStepCreated,
  applyStepDeleted,
  applyStepTransitionCreated,
  applyStepTransitionDeleted,
  applyStepUpdated,
  applyTaskCreated,
  applyTaskDeleted,
  applyTaskRunStepChanged,
  applyTaskStepChanged,
  applyTaskUpdated,
  applyWorkflowCreated,
  applyWorkflowDeleted,
  applyWorkflowTransitionCreated,
  applyWorkflowTransitionDeleted,
  applyWorkflowUpdated,
} from "./pipelineSummaryReducer";

/** Fetches per summary query before an overlapping event stream is accepted. */
export const MAX_SUMMARY_FETCH_ATTEMPTS = 3;

const noteSummaryChange = (scope: ProjectScope) =>
  markListChanged(queryKeys.pipelineSummary(scope));

export function usePipelineSummary(
  target: ProjectTarget = SELECTED_PROJECT_TARGET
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
            MAX_SUMMARY_FETCH_ATTEMPTS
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
    const applyToCache = (
      payload: { scope: ProjectScope },
      reducer: (summary: PipelineSummary) => PipelineSummary
    ) => {
      if (isStale()) return;
      const scope = retainedProject(payload);
      if (!scope) return;
      const queryKey = queryKeys.pipelineSummary(scope);
      const current = queryClient.getQueryData<PipelineSummary>(queryKey);
      if (!current) {
        // Nothing cached yet; a fetch in flight may predate this event.
        noteSummaryChange(scope);
        return;
      }
      const next = reducer(current);
      if (next === current) return;
      queryClient.setQueryData<PipelineSummary>(queryKey, next);
      noteSummaryChange(scope);
    };
    const invalidateSummary = (scope: ProjectScope) => {
      if (isStale() || !retainedProject({ scope })) return;
      const queryKey = queryKeys.pipelineSummary(scope);
      noteSummaryChange(scope);
      void queryClient.invalidateQueries({ queryKey, exact: true });
    };
    const unlistenPromises = [
      events.taskChangedEvent.listen((event) => {
        const { change_type, task } = event.payload;
        if (change_type === "Created" && task) {
          applyToCache(event.payload, (summary) =>
            applyTaskCreated(summary, task)
          );
          return;
        }
        if (change_type === "Updated") {
          const { previous } = event.payload;
          if (!task || !previous) return;
          const changesSummaryBucket =
            previous.archived !== undefined || previous.level !== undefined;
          if (!changesSummaryBucket) return;
          if (previous.current_step_id !== undefined) {
            invalidateSummary(event.payload.scope);
            return;
          }
          applyToCache(event.payload, (summary) =>
            applyTaskUpdated(summary, event.payload)
          );
          return;
        }
        if (change_type === "Deleted") {
          applyToCache(event.payload, (summary) =>
            applyTaskDeleted(summary, event.payload)
          );
        }
      }),
      events.taskStepChangedEvent.listen((event) => {
        applyToCache(event.payload, (summary) =>
          applyTaskStepChanged(summary, event.payload)
        );
      }),
      events.taskRunStepChangedEvent.listen((event) => {
        applyToCache(event.payload, (summary) =>
          applyTaskRunStepChanged(summary, event.payload)
        );
      }),
      events.stepChangedEvent.listen((event) => {
        const { change_type, step, step_id, workflow_id } = event.payload;
        if ((change_type === "Created" || change_type === "Updated") && step) {
          const apply =
            change_type === "Created" ? applyStepCreated : applyStepUpdated;
          applyToCache(event.payload, (summary) => apply(summary, step));
          return;
        }
        if (change_type === "Deleted") {
          applyToCache(event.payload, (summary) =>
            applyStepDeleted(summary, step_id, workflow_id)
          );
        }
      }),
      events.stepTransitionChangedEvent.listen((event) => {
        const { change_type } = event.payload;
        if (change_type === "Created" || change_type === "Updated") {
          applyToCache(event.payload, (summary) =>
            applyStepTransitionCreated(summary, event.payload)
          );
          return;
        }
        if (change_type === "Deleted") {
          applyToCache(event.payload, (summary) =>
            applyStepTransitionDeleted(summary, event.payload)
          );
        }
      }),
      events.workflowChangedEvent.listen((event) => {
        const { change_type, workflow, workflow_id } = event.payload;
        if (change_type === "Created" && workflow) {
          applyToCache(event.payload, (summary) =>
            applyWorkflowCreated(summary, workflow)
          );
          return;
        }
        if (change_type === "Updated" && workflow) {
          applyToCache(event.payload, (summary) =>
            applyWorkflowUpdated(summary, workflow)
          );
          return;
        }
        if (change_type === "Deleted") {
          applyToCache(event.payload, (summary) =>
            applyWorkflowDeleted(summary, workflow_id)
          );
        }
      }),
      events.workflowTransitionChangedEvent.listen((event) => {
        const { change_type } = event.payload;
        if (change_type === "Created") {
          applyToCache(event.payload, (summary) =>
            applyWorkflowTransitionCreated(summary, event.payload)
          );
          return;
        }
        if (change_type === "Deleted") {
          applyToCache(event.payload, (summary) =>
            applyWorkflowTransitionDeleted(summary, event.payload)
          );
        }
      }),
    ];

    return () => {
      cancelled = true;
      unlistenPromises.forEach((promise) => {
        void promise.then((unlisten) => unlisten()).catch(() => {});
      });
    };
  }, [connection]);
}

export type { PipelineSummary, PipelineWorkflow, PipelineStep };