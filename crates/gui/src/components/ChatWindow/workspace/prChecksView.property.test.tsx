import { cleanup, render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { GithubCheckStatus, GithubPrCheck } from "../../../bindings";
import { CHECKS_STALE_AFTER_MS, IDLE_PR_ENTRY, type PrWriteState, type WorktreePrEntry } from "../../../query/githubPrView";
import type { LinkedPr } from "../../../query/prLinks";
import { required } from "../../../test/required";
import { ChatHeaderPrChip } from "../GithubPr";
import { checkCountsLabel, checkDuration, checksFreshness, countChecks, formatAge, formatCountdown, jobsInRun, viewChecks, type PrCheckCounts } from "./prChecksView";

const STATUSES: GithubCheckStatus[] = ["failed", "running", "queued", "passed"];
const [IDS, RUNS, NAMES, NOW] = [["c1", "c2", "c3", "c4", "c5"], ["run-1", "run-2"], ["build", "Build", "lint", "lint-a", "test", "a"], Date.UTC(2026, 10, 26, 12)];
const writeState: gs.Generator<PrWriteState> = gs.oneOf<PrWriteState>(
  gs.just({ status: "requesting" }),
  gs.integers({ minValue: 0, maxValue: 1_000 }).map((at): PrWriteState => ({ status: "requested", at })),
  gs.just({ status: "failed", message: "HTTP 502" })
);
const overrides = (keys: string[]) => gs.arrays(gs.tuples(gs.sampledFrom(keys), writeState), { maxSize: 6 }).map((p) => Object.fromEntries(p));
const checkGen: gs.Generator<GithubPrCheck> = gs.tuples(gs.sampledFrom(IDS), gs.sampledFrom(NAMES), gs.sampledFrom(STATUSES), gs.optional(gs.sampledFrom(RUNS))).map(([id, name, status, actionsRun]) => ({
  id, name, provider: "GitHub Actions", status, outcome: status === "failed" ? "failure" : null, startedAt: null, completedAt: null,
  url: null, summary: null, failedStep: null, actionsJob: actionsRun !== null, actionsRun, rerun: "not_applicable", cancel: "not_applicable",
}));
const entryGen: gs.Generator<WorktreePrEntry> = gs.tuples(gs.optional(gs.arrays(checkGen, { maxSize: 8 })), overrides([...IDS, "gone"]), overrides([...RUNS, "run-gone"])).map(([checks, reruns, cancels]) => ({
  ...IDLE_PR_ENTRY, snapshot: checks === null ? null : { prNumber: 7, repo: "example/demo-repo", headSha: "sha", checks, truncated: false }, reruns, cancels,
}));
const hasOwn = (o: object, k: string) => Object.prototype.hasOwnProperty.call(o, k);
function naiveCounts(entry: WorktreePrEntry): PrCheckCounts {
  const checks = entry.snapshot?.checks ?? [];
  const tally = (s: GithubCheckStatus) => checks.filter((c) => c.status === s).length;
  const rerunning = checks.filter((c) => c.status === "failed" && hasOwn(entry.reruns, c.id) && required(entry.reruns[c.id]).status === "requested").length;
  return { failed: tally("failed") - rerunning, running: tally("running"), queued: tally("queued") + rerunning, passed: tally("passed"), total: checks.length };
}

function assertViewsMatch(entry: WorktreePrEntry, views: ReturnType<typeof viewChecks>) {
  for (let i = 1; i < views.length; i++) {
    const [a, b] = [required(views[i - 1]), required(views[i])];
    expect(STATUSES.indexOf(a.status) - STATUSES.indexOf(b.status) || a.check.name.localeCompare(b.check.name)).toBeLessThanOrEqual(0);
  }
  for (const v of views) {
    const rerun = hasOwn(entry.reruns, v.check.id) ? entry.reruns[v.check.id] : null;
    const cancel = v.check.actionsRun !== null && hasOwn(entry.cancels, v.check.actionsRun) ? entry.cancels[v.check.actionsRun] : null;
    expect([v.rerun, v.cancel, v.status]).toEqual([rerun, cancel, v.check.status === "failed" && rerun?.status === "requested" ? "queued" : v.check.status]);
  }
}

test("viewChecks, countChecks, jobsInRun and checkCountsLabel satisfy their invariants", () => {
  hegel.test((tc) => {
    const entry = tc.draw(entryGen);
    const checks = entry.snapshot?.checks ?? [];
    const views = viewChecks(entry);
    const counts = countChecks(views);
    expect(counts).toEqual(naiveCounts(entry));
    expect(views).toHaveLength(checks.length);
    expect(new Set(views.map((v) => v.check))).toEqual(new Set(checks));
    assertViewsMatch(entry, views);
    const run = tc.draw(gs.optional(gs.sampledFrom([...RUNS, "run-gone"])));
    expect(jobsInRun(views, run)).toBe(run === null ? 0 : views.filter((v) => v.check.actionsRun === run && ["running", "queued"].includes(v.status)).length);
    expect(checkCountsLabel(counts)).toBe(counts.total === 0 ? "No checks" : STATUSES.filter((s) => counts[s] > 0).map((s) => `${String(counts[s])} ${s}`).join(", "));
  });
});

const PR: LinkedPr = { host: "github.com", owner: "example", repo: "demo-repo", number: 7, title: "Demo", state: "open", url: "https://github.com/example/demo-repo/pull/7" };

test("header chip prioritizes failed > pending > passed and hides when empty", () => {
  hegel.test((tc) => {
    const entry = tc.draw(entryGen);
    const c = naiveCounts(entry);
    try {
      render(<ChatHeaderPrChip pr={PR} checks={countChecks(viewChecks(entry))} />);
      const chip = screen.queryByTestId("chat-header-pr-checks");
      const pending = c.running + c.queued;
      const shown = c.failed > 0 ? { s: "failed", n: c.failed } : pending > 0 ? { s: c.running > 0 ? "running" : "queued", n: pending } : c.total > 0 ? { s: "passed", n: c.passed } : null;
      if (!shown) { expect(chip).toBeNull(); return; }
      expect(chip?.className).toContain(`is-${shown.s}`);
      expect(chip?.textContent).toBe(String(shown.n));
    } finally { cleanup(); }
  });
});

const instant = gs.integers({ minValue: NOW - 864_000_000, maxValue: NOW + 864_000_000 });
const timestamp = gs.oneOf(instant.map((ms) => new Date(ms).toISOString()), gs.sampledFrom(["", "not a date", "NaN"]), gs.just(null));
const UNIT_S: Record<string, number> = { h: 3600, m: 60, s: 1 };
const spelledS = (t: string) => [...t.matchAll(/(\d+)([hms])/g)].reduce((s, [, n, u]) => s + Number(n) * (UNIT_S[u] ?? 0), 0);

const expectedAge = (s: number) => s < 5 ? "just now" : s < 60 ? `${String(s)}s ago` : s < 3600 ? `${String(Math.floor(s / 60))}m ago` : `${String(Math.floor(s / 3600))}h ago`;

test("ages, countdowns, and durations stay valid under clock skew and bad timestamps", () => {
  hegel.test((tc) => {
    const now = tc.draw(instant);
    const gap = tc.draw(gs.oneOf(gs.integers({ minValue: -10_000, maxValue: 10_000 }), gs.integers({ minValue: -864_000_000, maxValue: 864_000_000 })));
    const [s, rem] = [gap <= 0 ? 0 : Math.floor(gap / 1000), -gap <= 0 ? 0 : Math.ceil(-gap / 1000)];
    expect(formatAge(now - gap, now)).toBe(expectedAge(s));
    expect(formatCountdown(now - gap, now)).toBe(rem < 60 ? `${String(rem)}s` : `${String(Math.ceil(rem / 60))}m`);
    const [startedAt, completedAt] = [tc.draw(timestamp), tc.draw(timestamp)];
    const dur = checkDuration({ ...tc.draw(checkGen), startedAt, completedAt }, now);
    const [a, b] = [startedAt ? Date.parse(startedAt) : NaN, completedAt ? Date.parse(completedAt) : now];
    if (Number.isNaN(a) || Number.isNaN(b)) { expect(dur).toBeNull(); return; }
    expect(required(dur)).toMatch(/^(\d+h( \d+m)?|\d+m( \d+s)?|\d+s)$/);
    const elapsed = Math.max(0, Math.floor((b - a) / 1000));
    expect(spelledS(required(dur))).toBe(elapsed >= 3600 ? elapsed - (elapsed % 60) : elapsed);
  });
});

test("freshness follows failed > refreshing > loading > awaiting_push > stale > fresh", () => {
  hegel.test((tc) => {
    const read = tc.draw(gs.sampledFrom<WorktreePrEntry["read"]>([{ status: "idle" }, { status: "refreshing" }, { status: "failed", failure: { kind: "other", message: "offline", retryAfterSecs: null }, retryAt: NOW + 30_000, attempt: 1 }]));
    const [fetchedAt, awaitingHead, now] = [tc.draw(gs.optional(instant)), tc.draw(gs.optional(gs.just("sha-pushed"))), tc.draw(instant)];
    const entry = { ...tc.draw(entryGen), read, fetchedAt, awaitingHead };
    const f = checksFreshness(entry, now);
    expect(f.kind).toBe(read.status === "failed" ? "failed" : read.status === "refreshing" ? "refreshing" : fetchedAt === null ? "loading" : awaitingHead !== null ? "awaiting_push" : now - fetchedAt >= CHECKS_STALE_AFTER_MS ? "stale" : "fresh");
    if (f.kind !== "loading") expect(f.fetchedAt).toBe(fetchedAt);
    if (f.kind === "fresh") expect(f.head).toBe(entry.snapshot?.headSha ?? null);
  });
});
