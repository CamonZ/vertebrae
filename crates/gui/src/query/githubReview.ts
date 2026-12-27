import { queryOptions, useQuery } from "@tanstack/react-query";
import { useEffect } from "react";
import { commands, type GithubThreadWrite } from "../bindings";
import { isSameLinkedPr, type LinkedPr } from "./prLinks";
import { noticeNewThreads } from "../chat/reviewThreadNotices";
import { github, githubFailureOf, settleGithubCommand } from "./githubCommand";
import { branchLink } from "./githubPrQueries";
import { queryClient } from "./queryClient";
import { queryKeys } from "./queryKeys";

export function githubReviewThreadsQuery(path: string, branch: string, pr: LinkedPr | null, force = false) {
  const repo = pr ? pr.owner + "/" + pr.repo : "";
  const number = pr?.number ?? 0;
  const queryKey = queryKeys.github.threads(path, branch, repo, number);
  return queryOptions({
    queryKey,
    enabled: !!pr,
    staleTime: force ? 0 : Infinity,
    queryFn: async ({ signal }) => {
      const data = await github(() => commands.getGithubPrReviewThreads(path, branch, repo, number, force));
      signal.throwIfAborted();
      noticeNewThreads(JSON.stringify(queryKey), data);
      return data;
    },
  });
}

export function useReview(
  path: string,
  branch: string,
  pr: LinkedPr | null,
  at: number | null,
  head?: string
) {
  const query = useQuery(githubReviewThreadsQuery(path, branch, pr), queryClient);
  const last = query.dataUpdatedAt || query.errorUpdatedAt;
  const oid = query.data?.headOid;
  useEffect(() => {
    if (pr && last && at && last < at)
      void queryClient
        .fetchQuery({ ...githubReviewThreadsQuery(path, branch, pr, !!oid && oid !== head), staleTime: 0 })
        .catch(() => undefined);
  }, [pr, last, path, branch, at, oid, head]);
  return {
    data: query.data ?? null,
    loading: query.isFetching,
    error: query.error ? githubFailureOf(query.error) : null,
  };
}

/** Writes to a PR while it is the one shown, which by default its chats' link says. */
export function reviewPort(
  path: string,
  branch: string,
  pr: LinkedPr,
  linked = () => isSameLinkedPr(branchLink(path, branch)?.pr, pr)
) {
  const options = githubReviewThreadsQuery(path, branch, pr, true);
  const reread = async () => {
    if (!linked()) return null;
    await queryClient.cancelQueries(options);
    const threads = await queryClient.fetchQuery(options).catch(() => null);
    return linked() ? threads : null;
  };
  return {
    shown: () => (linked() ? (queryClient.getQueryData(options.queryKey) ?? null) : null),
    reread,
    send: async (write: GithubThreadWrite) => {
      if (!linked())
        return {
          outcome: {
            ok: false as const,
            failure: { kind: "rejected" as const, message: "PR no longer linked", retryAfterSecs: null },
          },
          threads: null,
        };
      const outcome = await settleGithubCommand(() =>
        commands.writeGithubPrReviewThread(path, branch, pr.owner + "/" + pr.repo, pr.number, write)
      );
      return { outcome, threads: await reread() };
    },
  };
}
