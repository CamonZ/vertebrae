/* eslint-disable react-refresh/only-export-components -- overlays and their helpers */
/**
 * Live-work overlays for an Atlas step (`WorkingPart.tsx`): the seismograph
 * for an agent's step, the conveyor for a step with no activity stream, and
 * the magazine for several runs on one step.
 *
 * A task can sit on a step for seconds or hours and nothing knows the end
 * in advance, so no overlay fills, counts down or lights toward completion.
 * Liveness comes from the agent's activity (tool calls, output), so a step
 * that has gone quiet says so in dim text, never in amber. Every overlay is
 * a pure function of its inputs.
 */
import type { ReactNode } from "react";
import type { BBox } from "../ChangeMark";
import { clamp, pop, windowed } from "../motion";
import { roleColor, type Role } from "../palette";
import { Line } from "../parts/kit";
import { SvgText, type TextRun } from "../SvgText";

/** One task sitting on a step. */
export interface WorkingState {
  /** Seconds the task has sat on the step. Open-ended. */
  readonly elapsed: number;
  /** Elapsed seconds at which the agent reported activity, oldest first. */
  readonly activity: readonly number[];
  /** Reduced motion: nothing laps, breathes or scrolls between snapshots. */
  readonly reduced: boolean;
}

/** Everything sitting on one step. */
export interface CrowdState {
  /** Working tasks, oldest first. */
  readonly tasks: readonly WorkingState[];
  /** Queued tasks, counting one that is still arriving. */
  readonly queued: number;
  readonly failed: number;
  /** Real seconds since the latest task arrived (absent when none has). */
  readonly arrivedAgo?: number;
}

/** Where an overlay draws: the step's frame box and outline, and the real clock. */
export interface WorkingScene {
  readonly bb: BBox;
  /** The frame's outline path (the chosen frame shape), clockwise from the top-left. */
  readonly outline: string;
  /** Real seconds on a clock shared by every step (keeps rims in phase). */
  readonly clock: number;
}

/** No activity for this long and the step reads as quiet. */
export const QUIET_AFTER = 120;

/** `45s`, `12m`, `1h 04m`, `2d 03h`. */
export function formatElapsed(s: number): string {
  const sec = Math.max(0, Math.floor(s));
  if (sec < 60) return `${sec}s`;
  const m = Math.floor(sec / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h ${String(m % 60).padStart(2, "0")}m`;
  return `${Math.floor(h / 24)}d ${String(h % 24).padStart(2, "0")}h`;
}

/** Seconds since the last activity (the whole stay when there was none). */
export function sinceActivity(w: WorkingState): number {
  const last = w.activity[w.activity.length - 1];
  return last === undefined ? w.elapsed : w.elapsed - last;
}

/** How long the task has been quiet, or 0 while it is active. */
export function quietFor(w: WorkingState): number {
  const s = sinceActivity(w);
  return s >= QUIET_AFTER ? s : 0;
}

/** Seconds since second `at` of the stay. */
const since = (w: WorkingState, at: number) => w.elapsed - at;

/** 0 → 1 → 0 over about half a second after the last activity. */
export function activityFlash(w: WorkingState): number {
  const last = w.activity[w.activity.length - 1];
  return last === undefined ? 0 : windowed(since(w, last), 0, 0.3);
}

/**
 * What the step's own mechanism reads to loop (`InferenceExtra.work`): the
 * shared clock, the activity flash, and still once quiet or reduced.
 */
export function mechanismWork(w: WorkingState, clock: number) {
  return {
    t: clock,
    pulse: activityFlash(w),
    still: w.reduced || quietFor(w) > 0,
  };
}

/**
 * What a busy step's own mechanism reads to loop (an execute or structured
 * step reports no activity): the shared clock, still under reduced motion.
 */
export function busyWork(w: WorkingState, clock: number) {
  return { t: clock, pulse: 0, still: w.reduced };
}

/** The status line of a crowd: counts by state, then the oldest stay. */
export function crowdStatusRuns(c: CrowdState): TextRun[] {
  const queued = settledQueued(c);
  const runs: TextRun[] = [];
  const add = (text: string, role: Role) =>
    runs.push([`${runs.length ? " · " : ""}${text}`, 600, role]);
  if (c.tasks.length) add(`${c.tasks.length} working`, "ink");
  if (queued) add(`${queued} queued`, "amber");
  if (c.failed) add(`${c.failed} failed`, "red");
  const oldest = c.tasks[0];
  if (oldest)
    runs.push([` · oldest ${formatElapsed(oldest.elapsed)}`, 400, "dim"]);
  return runs;
}

/** How long an arriving card takes to ride the in rail into the queue. */
export const ARRIVE = 0.5;

/** True while the latest arrival is still riding in (never under reduced motion). */
function arriving(c: CrowdState): boolean {
  return !(c.tasks[0]?.reduced ?? false) && (c.arrivedAgo ?? Infinity) < ARRIVE;
}

/** The queue as drawn and counted: an arrival joins it when its card lands. */
export function settledQueued(c: CrowdState): number {
  return arriving(c) ? Math.max(0, c.queued - 1) : c.queued;
}

/** A seated card (the task the step is working on). */
function SeatCard({
  x,
  y,
  role = "ink",
  hollow,
  angle = 0,
  label,
}: {
  x: number;
  y: number;
  role?: Role;
  hollow?: boolean;
  angle?: number;
  label?: string;
}) {
  return (
    <g transform={`translate(${x} ${y}) rotate(${angle})`}>
      <rect
        x={-18}
        y={-12}
        width={36}
        height={24}
        rx={4}
        fill={hollow ? roleColor("hole") : roleColor(role)}
        stroke={roleColor(role)}
        strokeWidth={2}
      />
      {label && (
        <SvgText
          x={0}
          y={1}
          runs={[[label, 600, hollow ? role : "bg"]]}
          size={18}
          align="center"
        />
      )}
    </g>
  );
}

/** The pen of the seismograph. */
function Pen({ x, y, role }: { x: number; y: number; role: Role }) {
  return <circle cx={x} cy={y} r={4} fill={roleColor(role)} />;
}

/** An overlay for one working task. */
export type Overlay = (scene: WorkingScene, w: WorkingState) => ReactNode;

/**
 * For an agent's step (it reports activity): a seismograph under the frame, the last three minutes of activity
 * scroll right to left, newest at the right. Quiet is a flat line; a short
 * stay shows where the task came in.
 */
export function seismograph({ bb }: WorkingScene, w: WorkingState) {
  const WINDOW = 180;
  const x0 = bb[0] + 12;
  const x1 = bb[0] + bb[2] - 12;
  const y = bb[1] + bb[3] + 22;
  const xAt = (age: number) => x1 - (age / WINDOW) * (x1 - x0);
  const entry = w.elapsed < WINDOW ? xAt(w.elapsed) : null;
  const recent = w.activity.filter((a) => w.elapsed - a <= WINDOW);
  return (
    <g data-working="seismograph">
      <Line x1={entry ?? x0} y1={y} x2={x1} y2={y} role="edge" w={2} />
      {entry != null && (
        <Line x1={entry} y1={y - 8} x2={entry} y2={y + 8} role="dim" w={3} />
      )}
      {recent.map((a) => {
        const dt = since(w, a);
        const k = w.reduced ? 1 : Math.min(1.1, pop(dt));
        const fresh = dt < 1.5;
        return (
          <Line
            key={a}
            x1={xAt(w.elapsed - a)}
            y1={y}
            x2={xAt(w.elapsed - a)}
            y2={y - 14 * k}
            role={fresh ? "ink" : "dim"}
            w={3}
          />
        );
      })}
      <Pen x={x1} y={y} role={quietFor(w) ? "edge" : "amber"} />
    </g>
  );
}

/** The strip under the frame, as the seismograph draws it. */
function strip(bb: BBox) {
  return {
    x0: bb[0] + 12,
    x1: bb[0] + bb[2] - 12,
    y: bb[1] + bb[3] + 22,
  };
}

const FEED = 12;
const PITCH = 16;

/**
 * For a step with no activity stream (an execute step runs a script, a
 * structured step makes one typed call): evenly spaced ticks feed out of the
 * pen on the seismograph's strip, steady and uniform, on the shared clock.
 * Nothing goes quiet or flashes. The 12 px/s feed is new to VL-06.
 */
export function conveyor({ bb, clock }: WorkingScene, w: WorkingState) {
  const { x0, x1, y } = strip(bb);
  const shift = w.reduced ? 0 : (clock * FEED) % PITCH;
  const ticks: number[] = [];
  for (let x = x1 - PITCH + shift; x >= x0; x -= PITCH) ticks.push(x);
  return (
    <g data-working="conveyor">
      <Line x1={x0} y1={y} x2={x1} y2={y} role="edge" w={2} />
      {ticks.map((x) => (
        <Line key={x} x1={x} y1={y - 5} x2={x} y2={y} role="edge" w={2} />
      ))}
      <Pen x={x1} y={y} role="amber" />
    </g>
  );
}

/** Press centre of a step box (the seat). */
const seat = (bb: BBox) => [bb[0] + bb[2] / 2, bb[1] + bb[3] / 2] as const;

/**
 * Several runs on one step: a magazine above the in port holds the queue as stacked slats (up to
 * seven, then +N); the seated card carries the working count; failures drop
 * into a reject bin under the in port. Both appear only when they hold something.
 */
export function magazine(scene: WorkingScene, c: CrowdState, working: Overlay) {
  const { bb } = scene;
  const [cx, cy] = seat(bb);
  const railY = bb[1] + bb[3] / 2;
  const mx = bb[0] - 54;
  // A task arriving rides the in rail into the magazine; its slat lands
  // when the card does, so the count changes on arrival, not before.
  const ago = c.arrivedAgo ?? Infinity;
  const reduced = c.tasks[0]?.reduced ?? false;
  const riding = arriving(c);
  const landed = riding ? 0 : Math.min(1.1, reduced ? 1 : pop(ago - ARRIVE));
  const queued = settledQueued(c);
  const slats = Math.min(queued, 7);
  const ride = Math.min(1, clamp(ago));
  const binY = railY + 30;
  return (
    <g data-crowd="magazine">
      {c.tasks.length > 0 && (
        <SeatCard
          x={cx}
          y={cy}
          label={c.tasks.length > 1 ? `${c.tasks.length}` : undefined}
        />
      )}
      {(queued > 0 || riding) && (
        <rect
          x={mx}
          y={railY - 84}
          width={40}
          height={72}
          rx={4}
          fill="none"
          stroke={roleColor("edge")}
          strokeWidth={2}
        />
      )}
      {Array.from({ length: slats }, (_, i) => {
        // The newest slat (the arrival) settles in as the card lands.
        const k = i === slats - 1 && ago < ARRIVE + 1 ? landed : 1;
        return (
          <rect
            key={i}
            x={mx + 6 + 14 * (1 - k)}
            y={railY - 22 - i * 9}
            width={28 * k}
            height={5}
            rx={2}
            fill={roleColor("amber")}
          />
        );
      })}
      {riding && (
        <SeatCard x={mx - 70 + 90 * ride} y={railY} role="amber" hollow />
      )}
      {queued > slats && (
        <SvgText
          x={mx + 20}
          y={railY - 100}
          runs={[[`+${queued - slats}`, 600, "amber"]]}
          size={18}
          align="center"
        />
      )}
      {c.failed > 0 && (
        <path
          d={`M${mx} ${binY} v28 h40 v-28`}
          fill="none"
          stroke={roleColor("edge")}
          strokeWidth={2}
          strokeLinejoin="round"
        />
      )}
      {Array.from({ length: Math.min(c.failed, 3) }, (_, i) => (
        <rect
          key={i}
          x={mx + 6}
          y={binY + 20 - i * 8}
          width={28}
          height={5}
          rx={2}
          fill={roleColor("red")}
        />
      ))}
      {c.tasks[0] && working(scene, c.tasks[0])}
    </g>
  );
}
