import { useEffect, useRef, useState } from "react";
import { useQueries } from "@tanstack/react-query";
import { commands, type GithubCiRun, type GithubPrCheck } from "../../bindings";
import { queryClient, queryKeys } from "../../query";
import { github, githubFailureOf } from "../../query/githubCommand";
import type { LinkedPr } from "../../query/prLinks";
import type { RunRead } from "./ciBars";

/** GitHub announces nothing: a run still going is read again this often. */
const RUNNING_INTERVAL_MS = 30_000;

const runsOf = (checks: readonly GithubPrCheck[]) => [
  ...new Set(checks.flatMap(({ actionsRun }) => actionsRun ?? [])),
];

/**
 * The workflow runs behind a pull request's checks. The latest attempt of
 * each is read again when its checks change; an earlier one never changes.
 */
export function useCiRuns(pr: LinkedPr, checks: readonly GithubPrCheck[]) {
  const { host } = pr;
  const repo = `${pr.owner}/${pr.repo}`;
  const runs = runsOf(checks);
  /** The attempt chosen of each run; the latest when there is none. */
  const [chosen, setChosen] = useState<Partial<Record<string, number>>>({});

  const results = useQueries(
    {
      queries: runs.map((run) => {
        const attempt = chosen[run] ?? null;
        return {
          queryKey: queryKeys.github.ciRun(host, repo, run, attempt),
          queryFn: () => github(() => commands.getGithubCiRun({ host, repo, run, attempt })),
          networkMode: "always" as const,
          staleTime: attempt === null ? RUNNING_INTERVAL_MS : Infinity,
          refetchInterval: ({ state }: { state: { data?: { finished: boolean } | undefined } }) =>
            state.data?.finished === false ? RUNNING_INTERVAL_MS : false,
        };
      }),
    },
    queryClient
  );

  const seen = checks.map(({ id, status }) => `${id}:${status}`).join();
  const read = useRef(seen);
  useEffect(() => {
    if (read.current === seen) return;
    read.current = seen;
    void queryClient.invalidateQueries({
      queryKey: queryKeys.github.ciRunsOf(host, repo),
      predicate: ({ queryKey }) => queryKey[queryKey.length - 1] === null,
    });
  }, [seen, host, repo]);

  return {
    runs: runs.map((id, index): RunRead => {
      const { data, error } = results[index] ?? {};
      const failure = error ? githubFailureOf(error) : null;
      if (data) return { id, state: "read", run: data, failure: null };
      // The latest attempt stays until the chosen one is there.
      const latest = queryClient.getQueryData<GithubCiRun>(queryKeys.github.ciRun(host, repo, id, null));
      if (latest) return { id, state: "read", run: latest, failure };
      return failure ? { id, state: "failed", failure } : { id, state: "loading" };
    }),
    choose: (run: string, attempt: number | undefined) => {
      setChosen((before) => ({ ...before, [run]: attempt }));
    },
    again: (run: string) => {
      void results[runs.indexOf(run)]?.refetch();
    },
  };
}
