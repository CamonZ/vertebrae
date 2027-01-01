import { matchQuery, type QueryKey } from "@tanstack/react-query";
import {
  commands,
  type CommandError,
  type ProjectScope,
  type Result,
  type RunExecution,
  type StepEvidence,
  type TaskRun,
} from "../bindings";
import { unwrapCommand } from "./commandResult";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";
import { renewPendingReads } from "./renewPendingReads";

/**
 * History is read whole and only ever replaced by another whole read, so a
 * late, repeated or reordered event cannot change what it says. Events and
 * reconnects ask for the next read.
 */
export interface RunExecutions {
  run: TaskRun;
  /** Every step execution of the run, oldest first. */
  executions: RunExecution[];
}

/** The root of a run's tree. A root run names no root. */
export function rootRunId(run: TaskRun): string {
  return run.root_task_run_id ?? run.id;
}

function verifyProject(run: TaskRun, scope: ProjectScope) {
  if (run.project_id !== scope.project_id)
    throw new Error("Run history belongs to another project");
}

/**
 * Sacrum pages from the newest row; the pages returned are in that order.
 * Replacing the account connection aborts the signal, so one history never
 * mixes two accounts.
 */
async function readAllPages<Page extends { next_cursor: string | null }>(
  readPage: (before: string | null) => Promise<Result<Page, CommandError>>,
  signal: AbortSignal
): Promise<[Page, ...Page[]]> {
  const read = async (before: string | null) => {
    const page = await unwrapCommand(readPage(before));
    signal.throwIfAborted();
    return page;
  };

  const first = await read(null);
  const pages: [Page, ...Page[]] = [first];
  const cursors = new Set<string>();

  for (let before = first.next_cursor; before !== null; ) {
    if (cursors.has(before)) throw new Error("Run history repeats a page");
    cursors.add(before);

    const page = await read(before);
    pages.push(page);
    before = page.next_cursor;
  }

  return pages;
}

/** Oldest first, each row once. */
function chronological<Row extends { id: string }>(newestFirst: Row[]): Row[] {
  return [
    ...new Map(newestFirst.map((row) => [row.id, row])).values(),
  ].reverse();
}

/** A root run and all its descendants in every status, oldest first. */
export function runTreeQueryOptions(scope: ProjectScope, rootId: string) {
  return {
    queryKey: queryKeys.runHistory.tree(scope, rootId),
    queryFn: async ({
      signal,
    }: {
      signal: AbortSignal;
    }): Promise<TaskRun[]> => {
      const pages = await readAllPages(
        (before) => commands.getRunTreePage(rootId, before, scope),
        signal
      );
      const runs = chronological(pages.flatMap((page) => page.runs));

      for (const run of runs) {
        verifyProject(run, scope);
        if (rootRunId(run) !== rootId)
          throw new Error("Run history belongs to another run");
      }
      return runs;
    },
  };
}

export function runExecutionsQueryOptions(scope: ProjectScope, runId: string) {
  return {
    queryKey: queryKeys.runHistory.executions(scope, runId),
    queryFn: async ({
      signal,
    }: {
      signal: AbortSignal;
    }): Promise<RunExecutions> => {
      const pages = await readAllPages(
        (before) => commands.getRunExecutionsPage(runId, before),
        signal
      );
      const { run } = pages[0];
      const executions = chronological(
        pages.flatMap((page) => page.executions)
      );

      verifyProject(run, scope);
      if (
        run.id !== runId ||
        executions.some((execution) => execution.task_run_id !== runId)
      )
        throw new Error("Run history belongs to another run");
      return { run, executions };
    },
  };
}

/** What one execution originally ran with, whatever its step says now. */
export function stepEvidenceQueryOptions(
  scope: ProjectScope,
  runId: string,
  executionId: string
) {
  return {
    queryKey: queryKeys.runHistory.evidence(scope, runId, executionId),
    queryFn: async ({
      signal,
    }: {
      signal: AbortSignal;
    }): Promise<StepEvidence> => {
      const evidence = await unwrapCommand(
        commands.getStepEvidence(runId, executionId)
      );
      signal.throwIfAborted();

      const { id, task_run_id } = evidence.execution;
      if (id !== executionId || task_run_id !== runId)
        throw new Error("Evidence belongs to another step execution");
      return evidence;
    },
  };
}

/** Reads shown history again now, and hidden history when it is next shown. */
function reload(queryKey: QueryKey) {
  renewPendingReads(
    (query) => matchQuery({ queryKey }, query),
    () => void queryClient.invalidateQueries({ queryKey })
  );
}

/** Runs were deleted, or changed without saying which tree they belong to. */
export function reloadRunTrees(scope: ProjectScope | null) {
  reload(queryKeys.runHistory.trees(scope));
}

/** A run was created or changed. */
export function reloadRunHistory(
  scope: ProjectScope,
  runId: string,
  run: TaskRun | null
) {
  if (run) reload(queryKeys.runHistory.tree(scope, rootRunId(run)));
  else reloadRunTrees(scope);
  reload(queryKeys.runHistory.executions(scope, runId));
}

/** A step execution was created or changed. */
export function reloadExecutionHistory(
  scope: ProjectScope,
  runId: string,
  executionId: string
) {
  reload(queryKeys.runHistory.executions(scope, runId));
  reload(queryKeys.runHistory.evidence(scope, runId, executionId));
}
