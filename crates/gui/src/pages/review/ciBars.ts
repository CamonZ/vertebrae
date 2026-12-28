import type {
  GithubCheckOutcome,
  GithubCheckStatus,
  GithubCiChain,
  GithubCiJob,
  GithubCiRun,
  GithubFailure,
  GithubPrCheck,
} from "../../bindings";
import { OUTCOME_NOTE } from "../../components/ChatWindow/workspace/prChecksView";
import { formatDurationMs } from "../../utils/formatDuration";

/** A workflow run behind the checks, as far as it is read. */
export type RunRead =
  | { id: string; state: "loading" }
  /** `failure`: the attempt chosen could not be read, so this is the latest. */
  | { id: string; state: "read"; run: GithubCiRun; failure: GithubFailure | null }
  | { id: string; state: "failed"; failure: GithubFailure };

/** A job with at least one time. All times are epoch milliseconds. */
export interface Bar {
  id: string;
  name: string;
  url: string | null;
  status: GithubCheckStatus;
  outcome: GithubCheckOutcome | null;
  /** When it began to wait; null when GitHub does not say. */
  created: number | null;
  /** Null while it waits for a runner, or if it never got one. */
  started: number | null;
  /** Now, while it is going. */
  end: number;
  going: boolean;
  /** What it needed, by name; null when not known. */
  needed: string[] | null;
  onChain: boolean;
}

export interface Span {
  start: number;
  end: number;
}

export interface TimelineGroup {
  id: string;
  name: string;
  bars: Bar[];
  /** Names of the jobs that take no bar. */
  skipped: string[];
  kept: string[];
  untimed: string[];
  /** From the first start to the last end; null before any job starts. */
  total: Span | null;
  going: boolean;
  /** Null for checks from elsewhere, which do not say what they need. */
  chain: GithubCiChain | null;
  attempts: { shown: number; latest: number } | null;
  /** Why the attempt asked for could not be read. Without a chain either, no
      attempt could, and the times are the checks' own. */
  failure: GithubFailure | null;
}

export interface Timeline {
  groups: TimelineGroup[];
  total: Span | null;
  going: boolean;
  /** What the shared axis covers, waiting included. */
  axis: Span | null;
}

const time = (at: string | null): number | null => {
  const parsed = at === null ? NaN : Date.parse(at);
  return Number.isNaN(parsed) ? null : parsed;
};

const isGoing = (status: GithubCheckStatus) => status === "running" || status === "queued";

type Entry = Omit<GithubCiJob, "needs" | "part">;

function barOf(job: Entry, now: number): Bar | null {
  const { id, name, url, status, outcome } = job;
  const created = time(job.createdAt);
  const started = time(job.startedAt);
  const from = started ?? created;
  const going = isGoing(status);
  const end = going ? now : time(job.completedAt);
  if (from === null || end === null) return null;
  return {
    id, name, url, status, outcome, created, started, going,
    // A clock behind GitHub's must not draw a job backwards.
    end: Math.max(from, end),
    needed: null, onChain: false,
  };
}

function totalOf(bars: readonly Bar[]): Span | null {
  const starts = bars.flatMap(({ started }) => started ?? []);
  if (starts.length === 0) return null;
  return { start: Math.min(...starts), end: Math.max(...bars.map(({ end }) => end)) };
}

/** A need of several jobs is one entry: a matrix may have dozens. */
function neededNames(job: GithubCiJob, byId: ReadonlyMap<string, GithubCiJob>): string[] | null {
  return job.needs?.map(({ key, jobs }) => {
    const only = jobs.length === 1 && jobs[0] ? byId.get(jobs[0]) : undefined;
    if (!only) return `${key} (${String(jobs.length)} jobs)`;
    return only.part === "skipped" ? `${only.name} (skipped)` : only.name;
  }) ?? null;
}

function ofRun(run: GithubCiRun, failure: GithubFailure | null, now: number): TimelineGroup {
  const byId = new Map(run.jobs.map((job) => [job.id, job]));
  const chain = new Set(run.chain.status === "known" ? run.chain.jobs : []);
  const names = (part: GithubCiJob["part"]) =>
    run.jobs.filter((job) => job.part === part).map(({ name }) => name);
  const bars: Bar[] = [];
  const untimed: string[] = [];
  for (const job of run.jobs) {
    if (job.part !== "ran") continue;
    const bar = barOf(job, now);
    if (bar)
      bars.push({
        ...bar,
        needed: neededNames(job, byId),
        onChain: chain.has(job.id),
      });
    else untimed.push(job.name);
  }
  return {
    id: run.id, name: run.name, bars, untimed,
    skipped: names("skipped"),
    kept: names("kept"),
    total: totalOf(bars),
    going: !run.finished,
    chain: run.chain,
    attempts: { shown: run.attempt, latest: run.latestAttempt },
    failure,
  };
}

/** The checks' own times: no waiting, and nothing about what they need. */
function ofChecks(
  id: string, name: string, checks: readonly GithubPrCheck[], now: number, failure: GithubFailure | null = null
): TimelineGroup {
  const ran = checks.filter(({ outcome }) => outcome !== "skipped");
  const drawn = ran.map((check) => ({
    name: check.name,
    bar: barOf({ ...check, createdAt: null, startedAt: check.status === "queued" ? null : check.startedAt }, now),
  }));
  const bars = drawn.flatMap(({ bar }) => bar ?? []).sort((a, b) => (a.started ?? 0) - (b.started ?? 0));
  return {
    id, name, bars, failure,
    untimed: drawn.filter(({ bar }) => !bar).map((each) => each.name),
    skipped: checks.filter(({ outcome }) => outcome === "skipped").map((check) => check.name),
    kept: [],
    total: totalOf(bars),
    going: bars.some(({ going }) => going),
    chain: null,
    attempts: null,
  };
}

const firstTime = ({ bars, total }: TimelineGroup) => total?.start ?? bars[0]?.created ?? Infinity;

/** Every check of a pull request on one time axis, grouped by workflow. */
export function timelineOf(
  checks: readonly GithubPrCheck[], runs: readonly RunRead[], now: number
): Timeline {
  const groups = runs.flatMap((read) => {
    if (read.state === "loading") return [];
    if (read.state === "read") return [ofRun(read.run, read.failure, now)];
    const own = checks.filter(({ actionsRun }) => actionsRun === read.id);
    return [ofChecks(read.id, `Workflow run ${read.id}`, own, now, read.failure)];
  });
  const elsewhere = checks.filter(({ actionsRun }) => actionsRun === null);
  for (const provider of new Set(elsewhere.map((check) => check.provider)))
    groups.push(ofChecks(provider, provider, elsewhere.filter((check) => check.provider === provider), now));
  groups.sort((a, b) => firstTime(a) - firstTime(b) || a.name.localeCompare(b.name));

  const bars = groups.flatMap((group) => group.bars);
  return {
    groups,
    total: totalOf(bars),
    going: groups.some(({ going }) => going),
    axis: bars.length === 0 ? null : {
      start: Math.min(...bars.map(({ created, started, end }) => Math.min(created ?? end, started ?? end))),
      end: Math.max(...bars.map(({ end }) => end)),
    },
  };
}

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const STEPS = [
  5 * SECOND, 15 * SECOND, 30 * SECOND, MINUTE, 2 * MINUTE, 5 * MINUTE, 10 * MINUTE, 15 * MINUTE, 30 * MINUTE,
  HOUR, 2 * HOUR, 6 * HOUR, 12 * HOUR,
];
const DAY = 24 * HOUR;
const MAX_TICKS = 7;

/** Round times since the first start, no more than fit beside each other. */
export function ticksOf(axis: Span, origin: number): { at: number; label: string }[] {
  const length = axis.end - origin;
  const step =
    STEPS.find((each) => length / each < MAX_TICKS) ?? DAY * Math.ceil(length / DAY / (MAX_TICKS - 1));
  const count = Math.max(0, Math.floor(length / step)) + 1;
  return Array.from({ length: count }, (_, index) => ({
    at: origin + index * step,
    label: index === 0 ? "0" : formatDurationMs(index * step),
  }));
}

/** How far along the axis a time is, in percent. */
export const placeOf = (at: number, { start, end }: Span) =>
  end === start ? 0 : ((at - start) / (end - start)) * 100;

const CLOCK = new Intl.DateTimeFormat(undefined, { hour: "2-digit", minute: "2-digit", second: "2-digit" });
const CALENDAR_DAY = new Intl.DateTimeFormat(undefined, { dateStyle: "medium" });

export const clock = (at: number) => CLOCK.format(at);
export const calendarDay = (at: number) => CALENDAR_DAY.format(at);

export const waitOf = ({ created, started, end }: Bar): number | null =>
  created === null ? null : Math.max(0, (started ?? end) - created);

export const lengthOf = ({ started, end }: Bar): number | null => (started === null ? null : end - started);

export const statusOf = ({ status, outcome }: Pick<Bar, "status" | "outcome">) =>
  (outcome && OUTCOME_NOTE[outcome]) ?? status;

/** The row's own figure: how long it ran, or that it only waited. */
export function lengthLabel(bar: Bar): string {
  const length = lengthOf(bar);
  return length === null ? "not started" : formatDurationMs(length);
}

function timesOf(bar: Bar): string[] {
  const { started, end, going, created } = bar;
  if (started === null)
    return [
      ...(created === null ? [] : [`Waiting since ${clock(created)}`]),
      going ? "Not started yet" : `Ended ${clock(end)} without starting`,
    ];
  const length = formatDurationMs(end - started);
  return [
    `Started ${clock(started)}`,
    ...(going ? [`Running for ${length}`] : [`Ended ${clock(end)}`, `Ran ${length}`]),
  ];
}

const neededSentence = (needed: readonly string[]) =>
  needed.length === 0 ? "Needed no other job" : `Needed ${needed.join(", ")}`;

/** A bar in words: its times, then what it needed. */
export function sentencesOf(bar: Bar): string[] {
  const wait = waitOf(bar);
  const times = timesOf(bar);
  if (wait !== null) times.push(`Waited ${formatDurationMs(wait)} for a runner`);
  return [times.join(" · "), ...(bar.needed ? [neededSentence(bar.needed)] : [])];
}
