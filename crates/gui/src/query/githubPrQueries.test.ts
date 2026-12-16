import { afterEach, expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { commands, type GithubPrPollRequest } from "../bindings";
import { queryClient } from "./queryClient";
import { githubPrRemoteQuery, mergeRequests, retryDelay } from "./githubPrQueries";
import { GithubCommandError } from "./githubCommand";

const request = (repo: string, n: number): GithubPrPollRequest => ({
  host: "github.com",
  repo,
  branches: ["head" + String(n)],
  numbers: [n],
});

afterEach(() => {
  vi.restoreAllMocks();
  queryClient.clear();
});

it("unions requests without mixing repository identities", () => {
  hegel.test((tc) => {
    const rows = tc.draw(
      gs.arrays(
        gs.tuples(gs.sampledFrom(["org/a", "ORG/A", "org/b"]), gs.integers({ minValue: 1, maxValue: 9 })),
        { maxSize: 24 }
      )
    );
    const merged = mergeRequests(rows.map(([repo, n]) => request(repo, n)));
    const repos = new Set(rows.map(([repo]) => repo.toLowerCase()));
    expect(merged).toHaveLength(repos.size);
    for (const repo of repos) {
      const ids = new Set(rows.filter(([name]) => name.toLowerCase() === repo).map(([, id]) => id));
      const found = merged.find((r) => r.repo.toLowerCase() === repo);
      expect(found?.numbers).toEqual([...ids].sort((a, b) => a - b));
      expect(found?.branches).toEqual([...ids].map((n) => "head" + String(n)).sort());
    }
  });
});

it("batches simultaneous queries and reuses a fresh result", async () => {
  const send = vi.spyOn(commands, "pollGithubPrs").mockImplementation((requests) =>
    Promise.resolve({
      status: "ok",
      data: {
        holdOffSecs: null,
        remotes: requests.map(({ host, repo }) => ({
          host,
          repo,
          openPrs: { status: "not_requested" },
          pullRequests: [],
        })),
      },
    })
  );
  const a = githubPrRemoteQuery(request("org/a", 1));
  const b = githubPrRemoteQuery(request("org/b", 2));
  await Promise.all([a, b, a].map((q) => queryClient.fetchQuery(q)));
  await queryClient.fetchQuery(a);
  expect(send).toHaveBeenCalledExactlyOnceWith([request("org/a", 1), request("org/b", 2)]);
});

it.each(["auth_expired", "gh_missing"] as const)("does not retry %s", async (kind) => {
  const send = vi
    .spyOn(commands, "pollGithubPrs")
    .mockResolvedValue({ status: "error", error: { kind, message: "blocked", retryAfterSecs: null } });
  await expect(queryClient.fetchQuery(githubPrRemoteQuery(request("org/a", 1)))).rejects.toThrow("blocked");
  expect(send).toHaveBeenCalledOnce();
});

it("honors explicit retry deadlines and caps exponential backoff", () => {
  const failure = (retryAfterSecs: number | null) =>
    new GithubCommandError({ kind: "rate_limited", message: "limited", retryAfterSecs });
  expect([0, 1, 2, 3, 4, 5].map((i) => retryDelay(i, failure(null)))).toEqual([
    30000, 60000, 120000, 240000, 300000, 300000,
  ]);
  expect(retryDelay(0, failure(720))).toBe(720000);
});
