/* eslint-disable react-refresh/only-export-components -- drawing primitives for the Atlas parts */
/**
 * Mechanism kit for the Atlas parts: lines, outlines, plates, pivots, gears,
 * wheels, coils, arcs and ticks in palette roles, plus the three motion
 * helpers the parts are allowed (VL-06): pop, clamp and the 4.2 rad/s spin. Everything is a pure function
 * of `t`; nothing schedules animation. State-coloured elements follow the
 * loop fade through the shared fixtures (`Disc`, `Bar`, `Lamp`, `Ring`,
 * `Spinner`, `Burst`, `Tile`).
 */
import { held, pop, workWave, type WorkClock } from "../motion";
import { roleColor, type CardRole, type Role } from "../palette";
import { SPINNER_SPEED } from "../fixtures";
import { Disc, Outline, Slab } from "./draw";

export const TAU = Math.PI * 2;
interface StrokeProps {
  readonly role?: Role;
  readonly w?: number;
  readonly dash?: string;
}

export function Line({
  x1,
  y1,
  x2,
  y2,
  role = "edge",
  w = 2,
  dash,
}: StrokeProps & { x1: number; y1: number; x2: number; y2: number }) {
  return (
    <line
      x1={x1}
      y1={y1}
      x2={x2}
      y2={y2}
      stroke={roleColor(role)}
      strokeWidth={w}
      strokeLinecap="round"
      strokeDasharray={dash}
    />
  );
}

export function Path({
  d,
  role = "edge",
  w = 2,
  dash,
  fill,
}: StrokeProps & { d: string; fill?: Role }) {
  return (
    <path
      d={d}
      fill={fill ? roleColor(fill) : "none"}
      stroke={roleColor(role)}
      strokeWidth={w}
      strokeLinecap="round"
      strokeLinejoin="round"
      strokeDasharray={dash}
    />
  );
}

export function Circle({
  cx,
  cy,
  r,
  role = "edge",
  w = 2,
  dash,
  fill,
}: StrokeProps & { cx: number; cy: number; r: number; fill?: Role }) {
  return (
    <circle
      cx={cx}
      cy={cy}
      r={r}
      fill={fill ? roleColor(fill) : "none"}
      stroke={roleColor(role)}
      strokeWidth={w}
      strokeDasharray={dash}
    />
  );
}

/** A filled disc in a state colour (follows the loop fade). */
export function Dot({
  cx,
  cy,
  r,
  role,
}: {
  cx: number;
  cy: number;
  r: number;
  role: Role;
}) {
  return <Disc x={cx} y={cy} r={r} fill={role} />;
}

/** A moving part: a filled rounded plate in plate grey (or another role). */
export function Plate({
  x,
  y,
  w,
  h,
  r = 2,
  role = "plate",
  stroke,
}: {
  x: number;
  y: number;
  w: number;
  h: number;
  r?: number;
  role?: Role;
  stroke?: Role;
}) {
  return <Slab x={x} y={y} w={w} h={h} r={r} role={role} stroke={stroke} />;
}

/** A stroke-only rounded rectangle (bays, trays, sockets, moulds). */
export function Box({
  x,
  y,
  w,
  h,
  r = 8,
  role = "edge",
  sw = 2,
  dash,
}: {
  x: number;
  y: number;
  w: number;
  h: number;
  r?: number;
  role?: Role;
  sw?: number;
  dash?: string;
}) {
  return (
    <Outline
      x={x}
      y={y}
      w={w}
      h={h}
      r={r}
      role={role}
      strokeWidth={sw}
      dash={dash}
    />
  );
}

/** A bar from a pivot at `angle` radians (arms, needles, levers, hammers). */
export function Pivot({
  px,
  py,
  len,
  angle,
  w = 5,
  role = "plate",
}: {
  px: number;
  py: number;
  len: number;
  angle: number;
  w?: number;
  role?: Role;
}) {
  return (
    <Line
      x1={px}
      y1={py}
      x2={px + len * Math.cos(angle)}
      y2={py + len * Math.sin(angle)}
      role={role}
      w={w}
    />
  );
}

/** A toothed wheel turned by `angle` radians about its centre. */
export function Gear({
  cx,
  cy,
  r,
  angle = 0,
  teeth = 8,
  role = "plate",
  w = 3.5,
}: {
  cx: number;
  cy: number;
  r: number;
  angle?: number;
  teeth?: number;
  role?: Role;
  w?: number;
}) {
  const deg = (angle * 180) / Math.PI;
  const color = roleColor(role);
  return (
    <g transform={`rotate(${deg} ${cx} ${cy})`}>
      <circle
        cx={cx}
        cy={cy}
        r={r}
        fill="none"
        stroke={color}
        strokeWidth={w}
      />
      {Array.from({ length: teeth }, (_, i) => {
        const a = (i * TAU) / teeth;
        return (
          <line
            key={i}
            x1={cx + r * Math.cos(a)}
            y1={cy + r * Math.sin(a)}
            x2={cx + (r + 5) * Math.cos(a)}
            y2={cy + (r + 5) * Math.sin(a)}
            stroke={color}
            strokeWidth={w}
            strokeLinecap="round"
          />
        );
      })}
      <circle cx={cx} cy={cy} r={Math.max(2, r * 0.3)} fill={color} />
    </g>
  );
}

/** A vertical plate post. */
export function Post({
  x,
  y0,
  y1,
  role = "plate",
  w = 4,
}: {
  x: number;
  y0: number;
  y1: number;
  role?: Role;
  w?: number;
}) {
  return <Line x1={x} y1={y0} x2={x} y2={y1} role={role} w={w} />;
}

/** Pop spring after `at` (0 before), capped at 1.1. */
export const popK = (t: number, at: number): number =>
  t >= at ? Math.min(1.1, pop(t - at)) : 0;

/** Clamp engaged at `a`, released at `b`. */
export const clampK = held;

/** Spin angle between `from` and `to` at the spinner speed; still outside, holding where it stopped. */
export function spinAngle(t: number, from: number, to: number): number {
  if (t <= from) return 0;
  return (Math.min(t, to) - from) * SPINNER_SPEED;
}

/**
 * The schema-check fixture in four shapes; each `[at, role]` flashes it for
 * 0.6 s (`CheckFrame` is the frame shape).
 */
export function Check({
  x,
  y,
  t,
  flashes,
  shape = "frame",
}: {
  x: number;
  y: number;
  t: number;
  flashes: readonly (readonly [number, CardRole])[];
  shape?: "frame" | "ring" | "plates" | "bracket";
}) {
  let role: CardRole = "edge";
  for (const [a, c] of flashes) if (t >= a && t < a + 0.6) role = c;
  const color = roleColor(role);
  const common = {
    fill: "none",
    stroke: color,
    strokeWidth: 2,
    strokeDasharray: "5 4",
  } as const;
  if (shape === "ring") return <circle cx={x} cy={y} r={18} {...common} />;
  if (shape === "plates")
    return (
      <>
        <rect x={x - 22} y={y - 16} width={44} height={6} rx={2} {...common} />
        <rect x={x - 22} y={y + 10} width={44} height={6} rx={2} {...common} />
      </>
    );
  if (shape === "bracket")
    return (
      <Path d={`M${x + 16} ${y - 14}h-30v28h30`} role={role} w={2} dash="5 4" />
    );
  return (
    <rect x={x - 22} y={y - 14} width={44} height={28} rx={5} {...common} />
  );
}

/* ---------- open-ended work (a task sitting on a step) ---------- */

export { WORK_RATE, workWave, type WorkClock } from "../motion";

/** A narrow peak travelling over `n` positions once a cycle: position `i`'s height. */
export function workChase(w: WorkClock, i: number, n: number): number {
  return Math.pow(workWave(w, (i * TAU) / n), 6);
}
