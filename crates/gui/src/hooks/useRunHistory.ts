import { skipToken, useQuery } from "@tanstack/react-query";
import { useMemo } from "react";
import type {
  ArtifactRevision,
  ProjectScope,
  RunExecution,
  StepEvidence,
  TaskRun,
} from "../bindings";
import type { AutomatedConversation } from "../chat/conversation";
import {
  artifactVersionQueryOptions,
  errorMessage,
  queryClient,
  queryKeys,
  runExecutionsQueryOptions,
  runTreeQueryOptions,
  stepEvidenceQueryOptions,
} from "../query";
import type { ExecutionArtifactSource } from "../query/artifactSource";
import { rootRunId, type RunExecutions } from "../query/runHistoryQueries";

/** One execution of a step, and the runs it started. */
export interface StepVisit {
  execution: RunExecution;
  childRuns: TaskRun[];
}

export interface RunHistory {
  run: TaskRun;
  /** The run that started this one. */
  parentRun: TaskRun | null;
  /** Every visit in order, including repeats, retries and steps without logs. */
  visits: StepVisit[];
  /** Child runs that name no visit of this run as their origin. */
  otherChildRuns: TaskRun[];
}

export type HistoryRead<T> =
  | { status: "loading" }
  | { status: "failed"; message: string; retry: () => void }
  /** `staleReason` says why `data` could not be brought up to date. */
  | { status: "ready"; data: T; staleReason: string | null; retry: () => void };

export function projectRunHistory(
  { run, executions }: RunExecutions,
  tree: readonly TaskRun[]
): RunHistory {
  const children = tree.filter(
    (candidate) => candidate.parent_task_run_id === run.id
  );
  const visited = new Set<string | null | undefined>(
    executions.map(({ id }) => id)
  );

  return {
    run: tree.find((candidate) => candidate.id === run.id) ?? run,
    parentRun:
      tree.find((candidate) => candidate.id === run.parent_task_run_id) ?? null,
    visits: executions.map((execution) => ({
      execution,
      childRuns: children.filter(
        (child) => child.triggered_by_step_execution_id === execution.id
      ),
    })),
    otherChildRuns: children.filter(
      (child) => !visited.has(child.triggered_by_step_execution_id)
    ),
  };
}

function historyRead<T>(
  data: T | undefined,
  error: Error | null,
  retry: () => void
): HistoryRead<T> {
  const message = error && errorMessage(error);
  if (data !== undefined)
    return { status: "ready", data, staleReason: message, retry };
  return message === null
    ? { status: "loading" }
    : { status: "failed", message, retry };
}

/**
 * What a run did, kept current by realtime events and reloaded on reconnect.
 * Nothing is read while there is no conversation.
 */
export function useRunHistory(
  conversation: AutomatedConversation | null
): HistoryRead<RunHistory> {
  const executions = useQuery(
    conversation
      ? runExecutionsQueryOptions(conversation.scope, conversation.runId)
      : { queryKey: queryKeys.runHistory.executions(null, ""), queryFn: skipToken },
    queryClient
  );
  const rootId = executions.data && rootRunId(executions.data.run);
  const tree = useQuery(
    conversation && rootId
      ? runTreeQueryOptions(conversation.scope, rootId)
      : {
          queryKey: queryKeys.runHistory.tree(conversation?.scope ?? null, ""),
          queryFn: skipToken,
        },
    queryClient
  );

  const history = useMemo(
    () =>
      executions.data &&
      tree.data &&
      projectRunHistory(executions.data, tree.data),
    [executions.data, tree.data]
  );

  return historyRead(history, executions.error ?? tree.error, () => {
    if (executions.error) void executions.refetch();
    if (tree.error) void tree.refetch();
  });
}

/** What one visit of the run originally ran with and produced. */
export function useStepEvidence(
  { scope, runId }: Pick<AutomatedConversation, "scope" | "runId">,
  executionId: string
): HistoryRead<StepEvidence> {
  const { data, error, refetch } = useQuery(
    stepEvidenceQueryOptions(scope, runId, executionId),
    queryClient
  );

  return historyRead(data, error, () => void refetch());
}

/** An artifact as one visit wrote it, whatever it holds now. */
export function useArtifactVersion(
  scope: ProjectScope,
  artifactId: string,
  source: ExecutionArtifactSource
): HistoryRead<ArtifactRevision> {
  const { data, error, refetch } = useQuery(
    artifactVersionQueryOptions(scope, artifactId, source),
    queryClient
  );

  return historyRead(data, error, () => void refetch());
}
