import { useEffect, useMemo, useState } from "react";
import { useQueries } from "@tanstack/react-query";
import { events, type StepExecution } from "../../../bindings";
import { useScopedSessionLogs } from "../../../hooks/useScopedSessionLogs";
import { queryClient, taskExecutionsQueryOptions } from "../../../query";
import { useSelectedProjectScope } from "../../../stores/projectSelection";
import { isActiveRunStatus } from "../../../utils/runState";
import type { PartWork } from "../../MachineDiagram/flow/partWork";
import { useRunConsoleTasks } from "../hooks/useRunConsoleTasks";
import { atlasWork, stepParts } from "./atlasWork";
import type { AtlasMachineFlow } from "./buildMachineFlow";

/** A stable `combine`, so the list only changes when a query's data does. */
const dataOf = (results: readonly { data: StepExecution[] | undefined }[]) =>
  results.map((r) => r.data);

const time = (iso: string | null | undefined) => {
  const ms = iso ? Date.parse(iso) : NaN;
  return Number.isFinite(ms) ? ms : undefined;
};

/**
 * Live work on the canvas's step parts: each task's active run on its
 * current step (the Run Console's task feed), when its step execution
 * started, the agent's activity (harness session logs) and arrivals
 * (`task_run_step_changed`).
 */
export function useAtlasWork(
  model: Pick<AtlasMachineFlow, "selections">
): ReadonlyMap<string, PartWork> {
  const { tasks } = useRunConsoleTasks();
  const generation = useSelectedProjectScope();
  const active = useMemo(
    () =>
      tasks.filter((t) =>
        isActiveRunStatus(t.run_controls?.active_run?.status)
      ),
    [tasks]
  );
  const executions = useQueries(
    {
      queries: active.map((t) => taskExecutionsQueryOptions(generation, t.id)),
      combine: dataOf,
    },
    queryClient
  );
  const executionIds = useMemo(
    () =>
      active.flatMap((t) => {
        const id = t.run_controls?.active_run?.latest_step_execution_id;
        return id ? [id] : [];
      }),
    [active]
  );
  const logs = useScopedSessionLogs(executionIds);
  const arrivals = useArrivals();
  const parts = useMemo(() => stepParts(model), [model]);
  return useMemo(() => {
    const enteredAt = new Map<string, number>();
    for (const list of executions)
      for (const exec of list ?? []) {
        const at = time(exec.started_at);
        if (at !== undefined && exec.id) enteredAt.set(exec.id, at);
      }
    const activity = new Map<string, number[]>();
    for (const [id, bucket] of Object.entries(logs))
      activity.set(
        id,
        bucket.logs
          .flatMap((log) => {
            const at = time(log.created_at);
            return at === undefined ? [] : [at];
          })
          .sort((a, b) => a - b)
      );
    return atlasWork({
      tasks: active,
      parts,
      enteredAt,
      activity,
      arrivals,
    });
  }, [active, arrivals, executions, logs, parts]);
}

/** When a run last arrived on each step (epoch ms), from realtime moves. */
function useArrivals(): ReadonlyMap<string, number> {
  const [arrivals, setArrivals] = useState<ReadonlyMap<string, number>>(
    () => new Map()
  );
  useEffect(() => {
    let stop: (() => void) | null = null;
    let cancelled = false;
    void events.taskRunStepChangedEvent
      .listen(({ payload }) => {
        const to = payload.to_step_id;
        if (!to || !isActiveRunStatus(payload.status)) return;
        setArrivals((prev) => new Map(prev).set(to, Date.now()));
      })
      .then((unlisten) => {
        if (cancelled) unlisten();
        else stop = unlisten;
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
      stop?.();
    };
  }, []);
  return arrivals;
}
