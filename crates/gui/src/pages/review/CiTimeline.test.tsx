import { QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { openUrl } from "@tauri-apps/plugin-opener";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  commands,
  type GithubCiJob,
  type GithubCiRun,
  type GithubCiRunRequest,
  type GithubPrCheck,
} from "../../bindings";
import { queryClient } from "../../query";
import type { LinkedPr } from "../../query/prLinks";
import { check } from "../../test/fakeOutside";
import { clock } from "./ciBars";
import { CiTimeline } from "./CiTimeline";

vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(() => Promise.resolve()) }));

const pr: LinkedPr = {
  host: "github.com", owner: "example", repo: "demo-repo", number: 7, title: "Retry less", state: "merged",
  url: "https://github.com/example/demo-repo/pull/7",
};

const START = Date.parse("2026-12-28T02:00:00Z");
/** A time of the run, in seconds from its start, as GitHub writes it. */
const at = (seconds: number) => new Date(START + seconds * 1000).toISOString().replace(".000", "");

const job = (id: string, created: number, started: number | null, ended: number | null, own: Partial<GithubCiJob> = {}): GithubCiJob => ({
  id, name: id, url: `https://github.com/example/demo-repo/actions/runs/1/job/${id}`, part: "ran", needs: [],
  status: ended !== null ? "passed" : started === null ? "queued" : "running",
  outcome: ended === null ? null : "success",
  createdAt: at(created), startedAt: started === null ? null : at(started), completedAt: ended === null ? null : at(ended),
  ...own,
});

const run = (id: string, name: string, jobs: GithubCiJob[], own: Partial<GithubCiRun> = {}): GithubCiRun => ({
  id, name, url: null, attempt: 1, latestAttempt: 1, finished: true, jobs, chain: { status: "known", jobs: [] }, ...own,
});

const checkOf = (name: string, actionsRun: string | null, own: Partial<GithubPrCheck> = {}): GithubPrCheck => ({
  ...check(name, "passed"), actionsRun, ...own,
});

let runs: Map<string, GithubCiRun>;
let asked: GithubCiRunRequest[];

beforeEach(() => {
  runs = new Map();
  asked = [];
  vi.spyOn(commands, "getGithubCiRun").mockImplementation((request) => {
    asked.push(request);
    const found = runs.get(`${request.run}#${String(request.attempt)}`) ?? runs.get(request.run);
    return Promise.resolve(
      found
        ? { status: "ok", data: found }
        : { status: "error", error: { kind: "other", message: "GitHub is away", retryAfterSecs: null } }
    );
  });
});

afterEach(() => {
  cleanup();
  queryClient.clear();
  vi.useRealTimers();
  vi.restoreAllMocks();
});

const show = (checks: GithubPrCheck[]) => {
  const tree = (now: GithubPrCheck[]) => (
    <QueryClientProvider client={queryClient}><CiTimeline pr={pr} checks={now} truncated={false} /></QueryClientProvider>
  );
  const view = render(tree(checks));
  return (now: GithubPrCheck[]) => { view.rerender(tree(now)); };
};

const group = (name: string) => screen.findByRole("region", { name });
const bars = (within_: HTMLElement) => within(within_).getAllByRole("listitem").map((row) => within(row).getByRole("button"));
const styleOf = (row: HTMLElement | undefined, part: string) => {
  const drawn = row?.querySelector<HTMLElement>(`.ci-track > .${part}`);
  return drawn && [Math.round(parseFloat(drawn.style.left)), Math.round(parseFloat(drawn.style.width))];
};

test("two workflows share one axis, each with its bars, waits, total and chain", async () => {
  runs.set("1", run("1", "CI", [
    job("build", 0, 20, 100),
    job("test", 100, 120, 200, { needs: [{ key: "build", jobs: ["build"] }] }),
  ], { chain: { status: "known", jobs: ["build", "test"] } }));
  runs.set("2", run("2", "Acceptance", [job("image", 0, 40, 80), job("lint", 0, 50, 60)], { chain: { status: "known", jobs: ["image"] } }));
  show([checkOf("build", "1"), checkOf("test", "1"), checkOf("image", "2")]);

  const [build, tested] = bars(await group("CI"));
  expect([styleOf(build, "ci-wait"), styleOf(build, "ci-bar")]).toEqual([[0, 10], [10, 40]]);
  expect([styleOf(tested, "ci-wait"), styleOf(tested, "ci-bar")]).toEqual([[50, 10], [60, 40]]);
  const [image, lint] = bars(await group("Acceptance"));
  expect(styleOf(image, "ci-bar")).toEqual([20, 20]);
  expect(image).toHaveAttribute("data-chain");
  expect(lint).not.toHaveAttribute("data-chain");

  expect(await group("CI")).toHaveTextContent(/^CI3m/);
  expect(screen.getByText(/from first start to last end/)).toHaveTextContent(/^3m from first start to last end/);
});

test("every bar says its times and needs to the keyboard, and opens on GitHub", async () => {
  runs.set("1", run("1", "CI", [
    job("build", 0, 20, 100),
    job("a", 100, 101, 110), job("b", 100, 101, 130),
    job("done", 130, 135, 200, { needs: [{ key: "build", jobs: ["build"] }, { key: "matrix", jobs: ["a", "b"] }] }),
  ], { chain: { status: "known", jobs: ["b", "done"] } }));
  show([checkOf("build", "1")]);
  await group("CI");

  await userEvent.tab();
  expect(screen.getByRole("button", { name: /^build, passed/ })).toHaveFocus();
  await userEvent.keyboard("{ArrowDown}{ArrowDown}{ArrowDown}{ArrowDown}");
  const done = screen.getByRole("button", { name: /^done, passed/ });
  expect(done).toHaveFocus();
  const times = `Started ${clock(START + 135_000)} · Ended ${clock(START + 200_000)} · Ran 1m 5s · Waited 5s for a runner`;
  expect(done).toHaveAccessibleName(`done, passed. ${times}. Needed build, matrix (2 jobs). On the chain that set the total`);
  const detail = screen.getByTestId("ci-detail");
  expect(detail).toHaveTextContent(times);
  expect(detail).toHaveTextContent("Needed build, matrix (2 jobs)");

  await userEvent.keyboard("{Enter}");
  expect(openUrl).toHaveBeenCalledWith("https://github.com/example/demo-repo/actions/runs/1/job/done");
  await userEvent.keyboard("{Home}");
  expect(detail).toHaveTextContent("Needed no other job");
  await userEvent.hover(screen.getByRole("button", { name: /^b, passed/ }));
  expect(detail).toHaveTextContent(/^b passed/);
});

test("forty jobs take one tab stop and are all reached", async () => {
  const jobs = Array.from({ length: 40 }, (_, index) => job(`job ${String(index)}`, 0, index + 1, 100));
  runs.set("1", run("1", "CI", jobs));
  show([checkOf("build", "1")]);

  const rows = bars(await group("CI"));
  expect(rows).toHaveLength(40);
  expect(rows.filter(({ tabIndex }) => tabIndex === 0)).toHaveLength(1);
  await userEvent.tab();
  await userEvent.keyboard("{End}");
  expect(rows[39]).toHaveFocus();
});

test("skipped jobs and checks without times are named, not drawn", async () => {
  runs.set("1", run("1", "CI", [job("build", 0, 1, 10), job("publish", 10, null, 10, { part: "skipped", outcome: "skipped" })]));
  show([checkOf("build", "1"), checkOf("ci/legacy", null, { provider: "ci", completedAt: at(5) })]);

  const ci = await group("CI");
  expect(bars(ci)).toHaveLength(1);
  await userEvent.click(within(ci).getByText("1 skipped"));
  expect(within(ci).getByText(/publish/)).toBeVisible();
  const elsewhere = await group("ci");
  expect(within(elsewhere).queryAllByRole("listitem")).toHaveLength(0);
  expect(elsewhere).toHaveTextContent("1 without timesci/legacy");
});

test("why no chain is marked is said, with the times still drawn", async () => {
  runs.set("1", run("1", "Unmatched", [job("a", 0, 1, 10, { needs: null })], { chain: { status: "unmatched", reason: "no job in the workflow file has the name “a”" } }));
  runs.set("2", run("2", "Unread", [job("b", 0, 1, 10, { needs: null })], {
    chain: { status: "unreadable", path: ".github/workflows/ci.yml", failure: { kind: "other", message: "timed out", retryAfterSecs: null } },
  }));
  show([checkOf("a", "1"), checkOf("b", "2"), checkOf("c", "3", { startedAt: at(0), completedAt: at(30) })]);

  expect(await group("Unmatched")).toHaveTextContent("No chain is marked: no job in the workflow file has the name “a”.");
  const unread = await group("Unread");
  expect(unread).toHaveTextContent("No chain is marked: .github/workflows/ci.yml could not be read. timed out");
  expect(bars(unread)).toHaveLength(1);
  expect(bars(unread)[0]).not.toHaveAccessibleName(/Needed/);
  await userEvent.click(within(unread).getByRole("button", { name: "Try again" }));
  expect(asked.filter(({ run: id }) => id === "2")).toHaveLength(2);

  const failed = await group("Workflow run 3");
  expect(failed).toHaveTextContent("Only the checks’ own times are shown, without waiting or a chain: GitHub is away");
  expect(bars(failed)[0]).toHaveTextContent("30s");
});

test("a running job grows, one without a runner only waits, and a finished check is read again", async () => {
  vi.useFakeTimers({ shouldAdvanceTime: true, now: START + 60_000 });
  runs.set("1", run("1", "CI", [job("build", 0, 10, null), job("later", 0, null, null)], { finished: false, chain: { status: "unfinished" } }));
  const update = show([checkOf("build", "1", { status: "running" })]);

  const ci = await group("CI");
  expect(ci).toHaveTextContent("The chain that sets the total is marked when the run ends.");
  const [build, later] = bars(ci);
  expect(build).toHaveTextContent("50s");
  expect(later).toHaveTextContent("not started");
  expect(styleOf(later, "ci-bar")).toBeFalsy();
  act(() => { vi.advanceTimersByTime(5_000); });
  expect(build).toHaveTextContent("55s");
  expect(ci).toHaveTextContent(/so far/);

  runs.set("1", run("1", "CI", [job("build", 0, 10, 62)], { chain: { status: "known", jobs: ["build"] } }));
  update([checkOf("build", "1")]);
  await waitFor(() => { expect(screen.getByRole("button", { name: /^build, passed/ })).toHaveTextContent("52s"); });
});

test("an attempt that cannot be read leaves the latest one, and can be tried again", async () => {
  runs.set("1#null", run("1", "CI", [job("test", 100, 101, 110)], { attempt: 2, latestAttempt: 2 }));
  show([checkOf("test", "1")]);
  await userEvent.click(within(await group("CI")).getByRole("button", { name: /Attempt of CI/ }));
  await userEvent.click(await screen.findByRole("option", { name: "Attempt 1" }));

  const ci = await group("CI");
  expect(await within(ci).findByText(/That attempt could not be read: GitHub is away/)).toBeVisible();
  expect(bars(ci)).toHaveLength(1);
  runs.set("1#1", run("1", "CI", [job("build", 0, 1, 10), job("test", 10, 11, 20)], { attempt: 1, latestAttempt: 2 }));
  await userEvent.click(within(ci).getByRole("button", { name: "Try again" }));
  await waitFor(() => { expect(bars(ci)).toHaveLength(2); });
});

test("an earlier attempt can be chosen, and the latest again", async () => {
  runs.set("1", run("1", "CI", [job("test", 100, 101, 110), job("build", 100, 1, 10, { part: "kept" })], { attempt: 2, latestAttempt: 2 }));
  runs.set("1#1", run("1", "CI", [job("build", 0, 1, 10), job("test", 10, 11, 20, { status: "failed", outcome: "failure" })], { attempt: 1, latestAttempt: 2 }));
  show([checkOf("test", "1")]);

  const ci = await group("CI");
  expect(bars(ci)).toHaveLength(1);
  expect(ci).toHaveTextContent("1 not run again in this attempt");
  await userEvent.click(within(ci).getByRole("button", { name: /Attempt of CI/ }));
  await userEvent.click(await screen.findByRole("option", { name: "Attempt 1" }));
  await waitFor(async () => { expect(bars(await group("CI"))).toHaveLength(2); });
  expect(asked.map(({ attempt }) => attempt)).toEqual([null, 1]);
  await userEvent.click(within(await group("CI")).getByRole("button", { name: /Attempt of CI/ }));
  await userEvent.click(await screen.findByRole("option", { name: "Attempt 2, latest" }));
  await waitFor(async () => { expect(bars(await group("CI"))).toHaveLength(1); });
});
