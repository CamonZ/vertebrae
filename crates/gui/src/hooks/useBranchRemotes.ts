import { keepPreviousData, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import {
  commands,
  type BranchPr,
  type BranchPrs,
  type BranchStanding,
  type GithubFailure,
  type GithubPrChecks,
  type GithubPrPollRequest,
  type GithubPrState,
  type PrBranch,
  type ProjectScope,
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

/** Once a branch is merged, what it does not share with its remote is not work left to do. */
export const standingToShow = (pr: { state: GithubPrState | null } | null, standing: BranchStanding | undefined) =>
  pr?.state === "merged" ? undefined : standing;

export type FoundPr = Extract<BranchPr, { status: "found" }>;

const branchKey = ({ name, remote }: Pick<PrBranch, "name" | "remote">) => `${remote ?? ""}:${name}`;

interface BranchPrsRead {
  root: string;
  prs: Map<string, BranchPr | undefined>;
  /** Why GitHub could not say for one branch at least. */
  failure: GithubFailure | null;
  /** When GitHub last answered. */
  readAt: number | null;
}

/** What any page last read of a branch's pull request, or that it has none. */
function lastAnswer(client: QueryClient, scope: ProjectScope | null, branch: string) {
  const reads = client
    .getQueriesData<BranchPrsRead>({ queryKey: queryKeys.github.branchPrs(scope) })
    .flatMap(([, read]) => {
      const pr = read?.prs.get(branch);
      return pr && pr.status !== "failed" ? [{ pr, readAt: read?.readAt ?? 0 }] : [];
    });

  return reads.sort((a, b) => b.readAt - a.readAt)[0];
}

/** The answers as shown: what was known last stays while GitHub cannot be reached. */
function branchPrsRead(
  client: QueryClient,
  scope: ProjectScope | null,
  branches: readonly PrBranch[],
  { root, prs }: BranchPrs,
  before: BranchPrsRead | undefined
): BranchPrsRead {
  const failed = prs.find((answer) => answer.status === "failed");
  const answered = !failed || prs.some(({ status }) => status === "found" || status === "none");
  const shown = branches.map((branch, index) => {
    const key = branchKey(branch);
    const answer = prs.at(index);
    return { key, answer, last: answer?.status === "failed" ? lastAnswer(client, scope, key) : undefined };
  });
  const keptFrom = Math.max(before?.readAt ?? 0, ...shown.map(({ last }) => last?.readAt ?? 0));

  return {
    root,
    prs: new Map(shown.map(({ key, answer, last }) => [key, last?.pr ?? answer])),
    failure: failed?.failure ?? null,
    readAt: answered ? Date.now() : keptFrom || null,
  };
}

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
      const answers = await unwrapCommand(
        commands.getBranchPrs(requireProjectScope(scope).project_id, [...branches])
      );
      return branchPrsRead(client, scope, branches, answers, client.getQueryData(queryKey));
    },
    enabled: scope !== null && branches.length > 0,
    staleTime: GITHUB_STALE_TIME_MS,
    refetchInterval: GITHUB_INTERVAL_MS,
    refetchOnWindowFocus: true,
    placeholderData: keepPreviousData,
    // A Map is not merged with the last one.
    structuralSharing: false,
  });

  return {
    data: query.data,
    /** The daemon could not look at all. */
    error: query.error,
    /** Why GitHub could not say for one branch at least. */
    failure: query.data?.failure ?? null,
    readAt: query.data?.readAt ?? null,
    /** Whether a pull request may be missing, not only out of date. */
    isMissing: !query.data || [...query.data.prs.values()].some((answer) => answer?.status === "failed"),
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

const isChecksOf = (repo: string, number: number) => (checks: GithubPrChecks) =>
  checks.prNumber === number && checks.repo === repo;

/** The checks of a list's pull requests, read together. */
function useListChecks(found: readonly FoundPr[]) {
  const client = useQueryClient();
  const requests = mergeRequests(found.map(requestOf));
  const queryKey = queryKeys.github.listChecks(requests.map(({ host, repo, numbers }) => `${host}/${repo}#${numbers.join()}`));
  const { data } = useQuery({
    ...LOCAL_REVIEWS,
    queryKey,
    queryFn: async () => {
      const { remotes } = await github(() => commands.pollGithubPrs(requests));
      const before = client.getQueryData<GithubPrChecks[]>(queryKey);
      return remotes.flatMap(({ repo, pullRequests }) =>
        pullRequests.flatMap(({ number, result }) => {
          // What was read last stays while GitHub cannot be reached.
          const checks = result.status === "read" ? result.checks : before?.find(isChecksOf(repo, number));
          return checks ? [checks] : [];
        })
      );
    },
    enabled: requests.length > 0,
    staleTime: GITHUB_STALE_TIME_MS,
    refetchInterval: GITHUB_INTERVAL_MS,
    refetchOnWindowFocus: true,
    placeholderData: keepPreviousData,
  });

  return ({ pr }: FoundPr): GithubPrChecks | undefined =>
    data?.find(isChecksOf(`${pr.owner}/${pr.repo}`, pr.number));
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
      return {
        pr: own,
        checks: own ? checksOf(own) : undefined,
        // Until GitHub has answered, a merged branch would look unpushed.
        standing: prs.isPending ? undefined : standingToShow(own && own.pr, standingOf(branch.name)),
      };
    },
  };
}
