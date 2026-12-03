/**
 * Live work on a part: the active runs sitting on it, as the host reports
 * them. The scene draws the working overlay from this alone, so the
 * Atlas moves only while something is really working.
 */
import type { TextRun } from "../SvgText";
import {
  ARRIVE,
  QUIET_AFTER,
  crowdStatusRuns,
  formatElapsed,
  type CrowdState,
  type WorkingState,
} from "./workingOverlays";

/** One active run on a part, by its run status. */
export interface PartRun {
  readonly status: "working" | "queued" | "waiting";
  /** When the run entered the part (epoch ms), once known. */
  readonly since?: number;
  /** When the run reported activity (epoch ms), oldest first. */
  readonly activity?: readonly number[];
}

export interface PartWork {
  readonly runs: readonly PartRun[];
  /** Runs that failed here; absent until the host can report it. */
  readonly failed?: number;
  /** When the latest run arrived (epoch ms), for the queue's ride-in. */
  readonly arrivedAt?: number;
}

/** What a part with work draws: the working tasks, the crowd, the status. */
export interface PartWorkView {
  /** Working runs, oldest first (time known), as overlay inputs. */
  readonly tasks: readonly WorkingState[];
  readonly crowd: CrowdState;
  /** One working run and nothing else: the single overlay, not the crowd. */
  readonly single: boolean;
  /** Something is moving: a working run, or a card still riding in. */
  readonly animating: boolean;
  readonly status: TextRun[];
}

const seconds = (ms: number) => ms / 1000;

/** A working run as the overlays read it; an unknown entry time reads as 0. */
function workingState(
  run: PartRun,
  now: number,
  reduced: boolean
): WorkingState {
  const since = run.since ?? now;
  return {
    elapsed: Math.max(0, seconds(now - since)),
    activity: (run.activity ?? [])
      .filter((at) => at >= since && at <= now)
      .map((at) => seconds(at - since)),
    reduced,
  };
}

/** The oldest entry time among `runs`, if any is known. */
const oldest = (runs: readonly PartRun[]) =>
  runs.reduce<number | undefined>(
    (min, r) =>
      r.since === undefined ? min : Math.min(min ?? r.since, r.since),
    undefined
  );

/**
 * The overlay inputs at `now` (epoch ms). Working runs are the ones the
 * part is doing; queued runs wait for a slot; waiting runs (a gate, a
 * parent on its children) are not working, so they only say how long.
 */
export function partWorkView(
  work: PartWork,
  now: number,
  reduced: boolean
): PartWorkView {
  const working = work.runs
    .filter((r) => r.status === "working")
    .sort((a, b) => (a.since ?? now) - (b.since ?? now));
  const queued = work.runs.filter((r) => r.status === "queued").length;
  const waiting = work.runs.filter((r) => r.status === "waiting");
  const tasks = working.map((r) => workingState(r, now, reduced));
  const arrivedAgo =
    work.arrivedAt === undefined
      ? undefined
      : Math.max(0, seconds(now - work.arrivedAt));
  const crowd: CrowdState = {
    tasks,
    queued,
    failed: work.failed ?? 0,
    arrivedAgo,
  };
  const single = tasks.length === 1 && !queued && !crowd.failed;
  const riding = !reduced && arrivedAgo !== undefined && arrivedAgo < ARRIVE;
  return {
    tasks,
    crowd,
    single,
    animating: !reduced && (tasks.length > 0 || riding),
    status: tasks.length
      ? single
        ? workingStatus(working[0], tasks[0])
        : crowdStatusRuns(crowd)
      : idleStatus(waiting, queued, crowd.failed, now),
  };
}

/**
 * "working 12m" (time unknown: "working"); quiet is said in dim text, and
 * only after activity was seen: a run with none reported is not called quiet.
 */
function workingStatus(run: PartRun, w: WorkingState): TextRun[] {
  if (run.since === undefined) return [["working", 600, "ink"]];
  const last = w.activity[w.activity.length - 1];
  const quiet = last === undefined ? 0 : w.elapsed - last;
  return [
    ["working ", 400, "dim"],
    [formatElapsed(w.elapsed), 600, "ink"],
    ...(quiet >= QUIET_AFTER
      ? [[` · quiet ${formatElapsed(quiet)}`, 400, "dim"] as const]
      : []),
  ];
}

/** Nothing working: "1 waiting · 2m", "3 waiting · oldest 2h 13m", "2 queued". */
function idleStatus(
  waiting: readonly PartRun[],
  queued: number,
  failed: number,
  now: number
): TextRun[] {
  const runs: TextRun[] = [];
  const add = (text: string, role: TextRun[2]) =>
    runs.push([`${runs.length ? " · " : ""}${text}`, 600, role]);
  if (waiting.length) add(`${waiting.length} waiting`, "ink");
  if (queued) add(`${queued} queued`, "amber");
  if (failed) add(`${failed} failed`, "red");
  const since = oldest(waiting);
  if (since !== undefined)
    runs.push([
      ` · ${waiting.length > 1 ? "oldest " : ""}${formatElapsed(seconds(now - since))}`,
      400,
      "dim",
    ]);
  return runs;
}
