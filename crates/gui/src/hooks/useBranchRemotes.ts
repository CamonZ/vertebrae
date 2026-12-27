import { keepPreviousData, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  commands,
  type BranchPr,
  type BranchStanding,
  type GithubPrChecks,
  type GithubPrPollRequest,
  type PrBranch,
  type SyncBranch,
} from "../bindings";
import { queryKeys, unwrapCommand } from "../query";
import { github } from "../query/githubCommand";
import { mergeRequests } from "../query/githubPrQueries";
import { LOCAL_REVIEWS } from "../query/reviewQueries";
import { requireProjectScope, useSelectedProjectScope } from "../stores/projectSelection";

/** GitHub announces nothing, so what it holds is read again now and then. */
const GITHUB_STALE_TIME_MS = 30_000;
const GITHUB_INTERVAL_MS = 5 * 60_000;
/** A push or a fetch in a terminal announces nothing either. */
const LOCAL_INTERVAL_MS = 10_000;

export type FoundPr = Extract<BranchPr, { status: "found" }>;

const branchKey = ({ name, remote }: Pick<PrBranch, "name" | "remote">) => `${remote ?? ""}:${name}`;

/** The pull request of each branch, whether or not a chat knows of it. */
export function useBranchPrs(branches: readonly PrBranch[]) {
  const scope = useSelectedProjectScope();
  const asked = branches.map((branch) => `${branchKey(branch)}#${String(branch.pr?.number ?? "")}`);
  const client = useQueryClient();
  const queryKey = queryKeys.github.ofBranches(scope, asked);
  const query = useQuery({
    ...LOCAL_REVIEWS,
    queryKey,
    queryFn: async () => {
      const { root, prs } = await unwrapCommand(
        commands.getBranchPrs(requireProjectScope(scope).project_id, [...branches])
      );
      const before = client.getQueryData<{ prs: Map<string, BranchPr | undefined> }>(queryKey)?.prs;
      // A pull request once found stays while GitHub cannot be reached.
      const kept = (key: string, answer: BranchPr | undefined) => {
        const last = before?.get(key);
        return answer?.status === "failed" && last?.status === "found" ? last : answer;
      };
      return {
        root,
        prs: new Map(branches.map(branchKey).map((key, index) => [key, kept(key, prs[index])])),
      };
    },
    enabled: scope !== null && branches.length > 0,
    staleTime: GITHUB_STALE_TIME_MS,
    refetchInterval: GITHUB_INTERVAL_MS,
    refetchOnWindowFocus: true,
    placeholderData: keepPreviousData,
    // A Map is not merged with the last one.
    structuralSharing: false,
  });

  const answers = [...(query.data?.prs.values() ?? [])];
  const failed = answers.find((answer) => answer?.status === "failed");

  return {
    data: query.data,
    /** The daemon could not look at all. */
    error: query.error,
    /** Why GitHub could not say for one branch at least. */
    failure: failed?.status === "failed" ? failed.failure : null,
    isPending: query.isPending,
    isFetching: query.isFetching,
    refetch: query.refetch,
    prOf: (branch: Pick<PrBranch, "name" | "remote">) => query.data?.prs.get(branchKey(branch)),
  };
}

/** Where branches stand, worked out by the daemon each time. */
export function useStandings(branches: readonly SyncBranch[]) {
  const scope = useSelectedProjectScope();
  const query = useQuery({
    ...LOCAL_REVIEWS,
    queryKey: queryKeys.reviews.standing(scope, branches),
    queryFn: async () => {
      const standings = await unwrapCommand(
        commands.getBranchStandings(requireProjectScope(scope).project_id, [...branches])
      );
      return Object.fromEntries(branches.map(({ name }, index) => [name, standings[index]]));
    },
    enabled: scope !== null && branches.length > 0,
    refetchOnMount: "always",
    refetchInterval: LOCAL_INTERVAL_MS,
    placeholderData: keepPreviousData,
  });

  return { ...query, standingOf: (name: string): BranchStanding | undefined => query.data?.[name] };
}

const requestOf = ({ host, pr }: FoundPr): GithubPrPollRequest => ({
  host, repo: `${pr.owner}/${pr.repo}`, branches: [], numbers: [pr.number],
});

/** The checks of a list's pull requests, read together. */
function useListChecks(found: readonly FoundPr[]) {
  const requests = mergeRequests(found.map(requestOf));
  const { data } = useQuery({
    ...LOCAL_REVIEWS,
    queryKey: queryKeys.github.listChecks(requests.map(({ host, repo, numbers }) => `${host}/${repo}#${numbers.join()}`)),
    queryFn: async () => {
      const { remotes } = await github(() => commands.pollGithubPrs(requests));
      return remotes.flatMap(({ pullRequests }) =>
        pullRequests.flatMap(({ result }) => (result.status === "read" ? [result.checks] : []))
      );
    },
    enabled: requests.length > 0,
    staleTime: GITHUB_STALE_TIME_MS,
    refetchInterval: GITHUB_INTERVAL_MS,
    refetchOnWindowFocus: true,
    placeholderData: keepPreviousData,
  });

  return ({ pr }: FoundPr): GithubPrChecks | undefined =>
    data?.find(({ prNumber, repo }) => prNumber === pr.number && repo === `${pr.owner}/${pr.repo}`);
}

/** Each branch's pull request, its checks and where the branch stands. */
export function useBranchRemotes(branches: readonly PrBranch[]) {
  const prs = useBranchPrs(branches);
  const found = branches.flatMap((branch) => {
    const pr = prs.prOf(branch);
    return pr?.status === "found" ? [{ name: branch.name, pr }] : [];
  });
  const checksOf = useListChecks(found.map(({ pr }) => pr));
  const headOf = (name: string) => {
    const own = found.find((each) => each.name === name)?.pr;
    return own ? (checksOf(own)?.headSha ?? own.head) : null;
  };
  const { standingOf } = useStandings(branches.map(({ name }) => ({ name, pr_head: headOf(name) })));

  return {
    lookup: prs,
    remoteOf: (branch: PrBranch) => {
      const pr = prs.prOf(branch);
      const own = pr?.status === "found" ? pr : null;
      return { pr: own, checks: own ? checksOf(own) : undefined, standing: standingOf(branch.name) };
    },
  };
}
