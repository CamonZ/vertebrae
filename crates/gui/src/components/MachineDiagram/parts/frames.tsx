/* eslint-disable react-refresh/only-export-components -- frame shapes beside their components */
/**
 * Part frame shapes: each Atlas part draws its main frame in one fixed
 * outline (`PART_FRAME`) instead of the rounded box. Every shape keeps the
 * frame's contract with the part: the W edge on the in port and the E edge
 * on the out ports (a pointed or rounded end meets them on its straight
 * side), the straight top edge through the N ports and anything mounted on
 * it, and the whole frame inside the declared box. Where a part's mechanisms
 * hug an edge or sit close to the top or bottom, the shape's cuts, tab, notch
 * and base stay clear of them; what a mechanism still draws past the outline
 * is clipped to it (`FrameClip`), so nothing hangs in the air outside a
 * shaped frame. The fill and stroke follow `PartBox` (dashed when the part is
 * removed). Each family adds one quiet detail in the edge colour, a seam,
 * strap or crease: never colour, never motion.
 */
import {
  Children,
  isValidElement,
  useId,
  type ReactElement,
  type ReactNode,
} from "react";
import type { BBox } from "../ChangeMark";
import { PartBox } from "../fixtures";
import { roleColor } from "../palette";
import { usePart } from "../partContext";

/** The outlines a frame may take besides the rounded box. */
export type FrameShape =
  | "chamfer"
  | "point"
  | "capsule"
  | "arch"
  | "tab"
  | "notch"
  | "shield"
  | "barrel";

/** `"box"` is the rounded box. */
export type FrameChoice = "box" | FrameShape;

/** The framed parts (the run end frames its stop and finish sides apart). */
export type FramedPart =
  | "inference step"
  | "structured step"
  | "execute step"
  | "route step"
  | "human gate"
  | "wait children"
  | "run end/stop"
  | "run end/finish"
  | "workflow"
  | "factory";

/** Each part's frame. The finish side of the run end draws no frame. */
export const PART_FRAME: Readonly<Record<FramedPart, FrameChoice>> = {
  "inference step": "capsule",
  "structured step": "tab",
  "execute step": "box",
  "route step": "point",
  "human gate": "shield",
  "wait children": "notch",
  "run end/stop": "chamfer",
  "run end/finish": "box",
  workflow: "barrel",
  factory: "arch",
};

/**
 * Where a part's frame meets the catalogue's rails and mechanisms, in part
 * space: the y of every W and E port (`frames.test.tsx` checks the ports
 * against the flow registry) and the x of every N port; what hugs an edge
 * and must stay on its straight part; how far the mechanisms keep from the
 * top and bottom edges, which bounds the tab, the notch and the base.
 */
export interface FramePorts {
  readonly w: readonly number[];
  readonly e: readonly number[];
  readonly top: readonly number[];
  readonly hug?: {
    readonly w?: readonly number[];
    readonly e?: readonly number[];
    readonly top?: readonly number[];
  };
  readonly clear?: { readonly top?: number; readonly bottom?: number };
}

export const NO_PORTS: FramePorts = { w: [], e: [], top: [] };

/** The step parts' and the run end's anchors; the stations derive theirs from their layout. */
export const PART_ANCHORS: Readonly<Record<string, FramePorts>> = {
  "inference step": {
    w: [200],
    e: [200],
    top: [380],
    hug: { w: [150, 250], e: [150, 250], top: [224, 244] },
    clear: { top: 10, bottom: 20 },
  },
  "structured step": {
    w: [200],
    e: [200],
    top: [],
    hug: { top: [224, 236, 264, 276] },
    clear: { top: 13 },
  },
  "execute step": {
    w: [200],
    e: [200],
    top: [350],
    hug: { top: [250, 306, 354, 440] },
    clear: { top: 8 },
  },
  "route step": {
    w: [200],
    e: [150, 200, 250],
    top: [],
    hug: { top: [210, 390] },
    clear: { top: 4 },
  },
  "human gate": { w: [210], e: [210], top: [400], clear: { top: 6 } },
  "wait children": {
    w: [235],
    e: [235],
    top: [],
    hug: { w: [126, 234] },
    clear: { top: 8 },
  },
  "run end": { w: [200], e: [200], top: [330] },
};

export interface FrameGeometry {
  /** The outline, clockwise from the top-left, straight segments and arcs. */
  readonly outline: string;
  /** The family's detail: hairlines inside the frame. */
  readonly details: readonly string[];
}

const f = (n: number) => (Number.isInteger(n) ? `${n}` : n.toFixed(1));
const clamp = (n: number, lo: number, hi: number) =>
  Math.max(lo, Math.min(hi, n));

/** The pointed frame's vertical cut at each corner. */
const POINT_CUT = 24;
/** Half a port pill: the straight side must hold the whole pill. */
const PORT_PILL = 16;

interface Span {
  x: number;
  y: number;
  X: number;
  Y: number;
  w: number;
  h: number;
  cx: number;
  cy: number;
  /** The W side's straight span: the ports and what hugs the edge (the centre when none). */
  w0: number;
  w1: number;
  e0: number;
  e1: number;
  /** Sorted top anchors: N ports and what hugs the top edge. */
  top: readonly number[];
  /** Room from the top edge's ends to the outermost top anchor. */
  topRoom: number;
  /** How far the mechanisms keep from the top and bottom edges. */
  clearTop: number;
  clearBottom: number;
}

function span(
  bb: readonly [number, number, number, number],
  p: FramePorts
): Span {
  const [x, y, w, h] = bb;
  const cy = y + h / 2;
  const side = (ports: readonly number[], hug: readonly number[] = []) => {
    const ys = [...ports, ...hug];
    return ys.length ? [Math.min(...ys), Math.max(...ys)] : ([cy, cy] as const);
  };
  const [w0, w1] = side(p.w, p.hug?.w);
  const [e0, e1] = side(p.e, p.hug?.e);
  const top = [...p.top, ...(p.hug?.top ?? [])].sort((a, b) => a - b);
  return {
    x,
    y,
    X: x + w,
    Y: y + h,
    w,
    h,
    cx: x + w / 2,
    cy,
    w0,
    w1,
    e0,
    e1,
    top,
    topRoom: top.length
      ? Math.max(0, Math.min(top[0] - x, x + w - top[top.length - 1]))
      : w / 2,
    clearTop: p.clear?.top ?? h / 2,
    clearBottom: p.clear?.bottom ?? h / 2,
  };
}

/** A segment parallel to `ab`, `k` inside the frame (toward `toward`), trimmed at both ends. */
function inset(
  a: readonly [number, number],
  b: readonly [number, number],
  k: number,
  trim: number,
  toward: readonly [number, number]
): string | null {
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  const len = Math.hypot(dx, dy);
  if (len < 2 * trim + 4) return null;
  // The unit normal that points toward the frame's centre.
  let nx = -dy / len;
  let ny = dx / len;
  if (nx * (toward[0] - a[0]) + ny * (toward[1] - a[1]) < 0) {
    nx = -nx;
    ny = -ny;
  }
  const ux = dx / len;
  const uy = dy / len;
  const p = (t: number) =>
    `${f(a[0] + nx * k + ux * t)} ${f(a[1] + ny * k + uy * t)}`;
  return `M${p(trim)}L${p(len - trim)}`;
}

/** Every shape's outline and detail for `bb` and the part's anchors. */
export function frameGeometry(
  shape: FrameShape,
  bb: readonly [number, number, number, number],
  p: FramePorts = NO_PORTS
): FrameGeometry {
  const s = span(bb, p);
  const { x, y, X, Y, w, h, cx, cy, w0, w1, e0, e1 } = s;
  // The smallest distance from a corner to the nearest straight-side anchor.
  const sideRoom = Math.min(w0 - y, Y - w1, e0 - y, Y - e1);
  const C: readonly [number, number] = [cx, cy];
  const keep = (d: string | null): d is string => d !== null;
  switch (shape) {
    case "chamfer": {
      // The top and bottom cuts take their own room: what hugs the top edge
      // bounds the one, the mechanisms' clearance from the bottom the other.
      const nominal = clamp(0.13 * Math.min(w, h), 10, 26);
      const ct = Math.max(6, Math.min(nominal, s.topRoom - 6, sideRoom - 4));
      const cb = Math.max(
        6,
        Math.min(nominal, s.clearBottom - 6, sideRoom - 4)
      );
      const outline = [
        `M${f(x + ct)} ${f(y)}`,
        `H${f(X - ct)}`,
        `L${f(X)} ${f(y + ct)}`,
        `V${f(Y - cb)}`,
        `L${f(X - cb)} ${f(Y)}`,
        `H${f(x + cb)}`,
        `L${f(x)} ${f(Y - cb)}`,
        `V${f(y + ct)}`,
        "Z",
      ].join("");
      // Bevel lines parallel to the cuts wide enough to hold one.
      const details = [
        ct >= 14 ? inset([x + ct, y], [x, y + ct], 6, 3, C) : null,
        ct >= 14 ? inset([X - ct, y], [X, y + ct], 6, 3, C) : null,
        cb >= 14 ? inset([X, Y - cb], [X - cb, Y], 6, 3, C) : null,
        cb >= 14 ? inset([x, Y - cb], [x + cb, Y], 6, 3, C) : null,
      ].filter(keep);
      return { outline, details };
    }
    case "point": {
      // The same cut at all four corners, from the box alone: the ports sit
      // on the straight sides, never on a slant, so the shape does not
      // change with where they are. The cut only shrinks when a port sits
      // closer to a corner than the cut plus its pill.
      const c = Math.max(8, Math.min(clamp(0.2 * w, 14, 44), s.topRoom - 6));
      const room = Math.min(w0 - y, e0 - y, Y - w1, Y - e1);
      const d = Math.max(8, Math.min(POINT_CUT, room - PORT_PILL));
      const outline = [
        `M${f(x + c)} ${f(y)}`,
        `H${f(X - c)}`,
        `L${f(X)} ${f(y + d)}`,
        `V${f(Y - d)}`,
        `L${f(X - c)} ${f(Y)}`,
        `H${f(x + c)}`,
        `L${f(x)} ${f(Y - d)}`,
        `V${f(y + d)}`,
        "Z",
      ].join("");
      // Facet lines parallel to the four slants.
      const details = [
        inset([x + c, y], [x, y + d], 6, 3, C),
        inset([X - c, y], [X, y + d], 6, 3, C),
        inset([X, Y - d], [X - c, Y], 6, 3, C),
        inset([x, Y - d], [x + c, Y], 6, 3, C),
      ].filter(keep);
      return { outline, details };
    }
    case "capsule": {
      const r = Math.max(
        8,
        Math.min(clamp(0.16 * w, 14, 36), s.topRoom - 6, w / 2 - 20)
      );
      const outline = [
        `M${f(x + r)} ${f(y)}`,
        `H${f(X - r)}`,
        `A${f(r)} ${f(e0 - y)} 0 0 1 ${f(X)} ${f(e0)}`,
        `V${f(e1)}`,
        `A${f(r)} ${f(Y - e1)} 0 0 1 ${f(X - r)} ${f(Y)}`,
        `H${f(x + r)}`,
        `A${f(r)} ${f(Y - w1)} 0 0 1 ${f(x)} ${f(w1)}`,
        `V${f(w0)}`,
        `A${f(r)} ${f(w0 - y)} 0 0 1 ${f(x + r)} ${f(y)}`,
        "Z",
      ].join("");
      // Seams where the ends meet the straight body.
      const seam = (sx: number, sy: number) =>
        `M${f(sx)} ${f(sy)}V${f(sy + 8)}`;
      const details = [
        seam(x + r, y + 5),
        seam(X - r, y + 5),
        seam(x + r, Y - 13),
        seam(X - r, Y - 13),
      ];
      return { outline, details };
    }
    case "arch": {
      const radius = (port0: number) => {
        const R = Math.min(clamp(0.5 * h, 18, 60), s.topRoom - 6, port0 - y);
        return R >= 12 ? R : 0;
      };
      const Rl = radius(w0);
      const Rr = radius(e0);
      const cb = Math.max(0, Math.min(10, h / 4, w / 4, s.clearBottom - 2));
      const outline = [
        `M${f(x)} ${f(y + Rl)}`,
        Rl ? `A${f(Rl)} ${f(Rl)} 0 0 1 ${f(x + Rl)} ${f(y)}` : "",
        `H${f(X - Rr)}`,
        Rr ? `A${f(Rr)} ${f(Rr)} 0 0 1 ${f(X)} ${f(y + Rr)}` : "",
        `V${f(Y - cb)}`,
        cb ? `L${f(X - cb)} ${f(Y)}` : "",
        `H${f(x + cb)}`,
        cb ? `L${f(x)} ${f(Y - cb)}` : "",
        "Z",
      ].join("");
      // A moulding parallel to each arc.
      const moulding = (R: number, ox: number) =>
        R
          ? `M${f(ox + 6)} ${f(y + R)}A${f(R - 6)} ${f(R - 6)} 0 0 1 ${f(ox + R)} ${f(y + 6)}`
          : null;
      const details = [moulding(Rl, x), moulding(Rr, X - 2 * Rr)].filter(keep);
      return { outline, details };
    }
    case "tab": {
      // A raised tab on the top edge over the top anchors (or centred);
      // its top is the box top, the body's top edge sits `d` below it,
      // never deeper than the mechanisms' clearance from the top.
      const d = Math.max(4, Math.min(16, h / 4, s.clearTop - 2));
      const [a, b] = s.top.length
        ? [
            Math.max(x + 6, s.top[0] - 20),
            Math.min(X - 6, s.top[s.top.length - 1] + 20),
          ]
        : [cx - 32, cx + 32];
      const outline = [
        `M${f(x)} ${f(y + d)}`,
        `H${f(a)}`,
        `V${f(y)}`,
        `H${f(b)}`,
        `V${f(y + d)}`,
        `H${f(X)}`,
        `V${f(Y)}`,
        `H${f(x)}`,
        "Z",
      ].join("");
      // The lid seam under the tab.
      return {
        outline,
        details: [`M${f(a + 4)} ${f(y + d)}H${f(b - 4)}`],
      };
    }
    case "notch": {
      // A recess in the widest free stretch of the top edge, clear of the
      // top anchors by 16 px each side and never deeper than the
      // mechanisms' clearance from the top.
      const d = Math.max(4, Math.min(16, h / 4, s.clearTop - 2));
      const cuts: [number, number][] = s.top.map((t) => [t - 16, t + 16]);
      const gaps: [number, number][] = [];
      let start = x + 6;
      for (const [ga, gb] of cuts) {
        if (ga > start) gaps.push([start, ga]);
        start = Math.max(start, gb);
      }
      if (X - 6 > start) gaps.push([start, X - 6]);
      const gap = gaps.sort((p, q) => q[1] - q[0] - (p[1] - p[0]))[0] ?? [
        x + 6,
        X - 6,
      ];
      const n = Math.max(20, Math.min(64, gap[1] - gap[0] - 4));
      const m = (gap[0] + gap[1]) / 2;
      const a = clamp(m - n / 2, x + 4, X - 4 - n);
      const b = a + n;
      const outline = [
        `M${f(x)} ${f(y)}`,
        `H${f(a)}`,
        `V${f(y + d)}`,
        `H${f(b)}`,
        `V${f(y)}`,
        `H${f(X)}`,
        `V${f(Y)}`,
        `H${f(x)}`,
        "Z",
      ].join("");
      // A lip under the notch's floor.
      return {
        outline,
        details: [`M${f(a + 5)} ${f(y + d + 3)}H${f(b - 5)}`],
      };
    }
    case "shield": {
      // Chamfered shoulders, sides straight past the ports, a tapered base
      // to a flat foot: as deep as the room below the ports and the
      // mechanisms' clearance from the bottom allow.
      const ct = Math.max(6, Math.min(14, s.topRoom - 6, sideRoom - 4));
      const room = Math.min(Y - Math.max(w1, e1) - 4, s.clearBottom - 2, 34);
      const base = room >= 8 ? room : 0;
      const bw = clamp(0.42 * w, 40, w - 24);
      const outline = [
        `M${f(x + ct)} ${f(y)}`,
        `H${f(X - ct)}`,
        `L${f(X)} ${f(y + ct)}`,
        `V${f(Y - base)}`,
        ...(base
          ? [
              `L${f(cx + bw / 2)} ${f(Y)}`,
              `H${f(cx - bw / 2)}`,
              `L${f(x)} ${f(Y - base)}`,
            ]
          : [`H${f(x)}`]),
        `V${f(y + ct)}`,
        "Z",
      ].join("");
      // The crease down the base, the base's seams and the shoulders'.
      const details = [
        base ? `M${f(cx)} ${f(Y - base - 10)}V${f(Y - 8)}` : null,
        ...(base
          ? [
              inset([X, Y - base], [cx + bw / 2, Y], 6, 3, C),
              inset([x, Y - base], [cx - bw / 2, Y], 6, 3, C),
            ]
          : []),
        inset([X - ct, y], [X, y + ct], 6, 3, C),
        inset([x + ct, y], [x, y + ct], 6, 3, C),
      ].filter(keep);
      return { outline, details };
    }
    case "barrel": {
      // Bowed W and E sides that stand furthest out on the ports' row.
      const b = Math.max(
        6,
        Math.min(clamp(0.1 * w, 8, 18), s.topRoom - 6, w / 2 - 20)
      );
      const bow = (
        c1: readonly [number, number],
        c2: readonly [number, number],
        to: readonly [number, number]
      ) =>
        `C${f(c1[0])} ${f(c1[1])} ${f(c2[0])} ${f(c2[1])} ${f(to[0])} ${f(to[1])}`;
      const outline = [
        `M${f(x + b)} ${f(y)}`,
        `H${f(X - b)}`,
        bow([X - 0.7 * b, y], [X, e0 - 0.5 * (e0 - y)], [X, e0]),
        `V${f(e1)}`,
        bow([X, e1 + 0.5 * (Y - e1)], [X - 0.7 * b, Y], [X - b, Y]),
        `H${f(x + b)}`,
        bow([x + 0.7 * b, Y], [x, w1 + 0.5 * (Y - w1)], [x, w1]),
        `V${f(w0)}`,
        bow([x, w0 - 0.5 * (w0 - y)], [x + 0.7 * b, y], [x + b, y]),
        "Z",
      ].join("");
      // Straps parallel to the bows, 6 px inside.
      const strap = (
        from: readonly [number, number],
        c1: readonly [number, number],
        c2: readonly [number, number],
        to: readonly [number, number]
      ) => `M${f(from[0])} ${f(from[1])}${bow(c1, c2, to)}`;
      const details = [
        strap(
          [X - b, y + 9],
          [X - 0.7 * b, y + 9],
          [X - 6, e0 - 0.5 * (e0 - y)],
          [X - 6, e0]
        ),
        strap(
          [X - 6, e1],
          [X - 6, e1 + 0.5 * (Y - e1)],
          [X - 0.7 * b, Y - 9],
          [X - b, Y - 9]
        ),
        strap(
          [x + 6, w1],
          [x + 6, w1 + 0.5 * (Y - w1)],
          [x + 0.7 * b, Y - 9],
          [x + b, Y - 9]
        ),
        strap(
          [x + b, y + 9],
          [x + 0.7 * b, y + 9],
          [x + 6, w0 - 0.5 * (w0 - y)],
          [x + 6, w0]
        ),
      ];
      return { outline, details };
    }
  }
}

/** The outline of `shape` in `[x, y, w, h]` for the part's anchors. */
export function framePath(
  shape: FrameShape,
  bb: readonly [number, number, number, number],
  p: FramePorts = NO_PORTS
): string {
  return frameGeometry(shape, bb, p).outline;
}

export interface ShapeBoxProps {
  shape: FrameShape;
  bb: BBox;
  ports?: FramePorts;
  dashed?: boolean;
  noFill?: boolean;
  opacity?: number;
}

/** A part frame of another shape, drawn with the `PartBox` fill and stroke. */
export function ShapeBox({
  shape,
  bb,
  ports = NO_PORTS,
  dashed,
  noFill,
  opacity = 1,
}: ShapeBoxProps) {
  const { removed } = usePart();
  const { outline, details } = frameGeometry(shape, bb, ports);
  return (
    <g className="md-box" data-frame={shape}>
      {!noFill && <path d={outline} fill={roleColor("fill")} />}
      <path
        className="md-box-edge"
        d={outline}
        fill="none"
        stroke={roleColor("edge")}
        strokeWidth={2}
        strokeLinejoin="round"
        strokeDasharray={dashed || removed ? "6 6" : undefined}
        opacity={opacity < 1 ? opacity : undefined}
        data-bb={bb.join(" ")}
      />
      {details.map((d) => (
        <path
          key={d}
          d={d}
          fill="none"
          stroke={roleColor("edge")}
          strokeWidth={1.2}
          strokeLinecap="round"
        />
      ))}
    </g>
  );
}

/**
 * Clips a part's mechanisms to its shaped frame's interior: a mechanism that reaches close to an edge would otherwise hang in
 * the air past a cut, bow or tab. With the box nothing is clipped and no
 * element is added.
 */
export function FrameClip({
  entity,
  bb,
  ports,
  children,
}: {
  entity: FramedPart;
  bb: BBox;
  ports?: FramePorts;
  children: ReactNode;
}) {
  const choice = PART_FRAME[entity];
  const id = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  if (choice === "box") return <>{children}</>;
  const { outline } = frameGeometry(
    choice,
    bb,
    ports ?? PART_ANCHORS[entity.split("/")[0]] ?? NO_PORTS
  );
  return (
    <g data-frame-clip={choice} clipPath={`url(#${id})`}>
      <clipPath id={id}>
        <path d={outline} />
      </clipPath>
      {children}
    </g>
  );
}

export interface PartFrameProps {
  /** The part whose frame this is (a step part, `run end/stop`, a station). */
  entity: FramedPart;
  x: number;
  y: number;
  w: number;
  h: number;
  /** Corner radius of the box (18, or 12 for small parts). */
  r?: number;
  /** The frame's anchors (the part's own unless given, as the stations do). */
  ports?: FramePorts;
}

/** A part's main frame in its shape (`PART_FRAME`); the box is `PartBox`. */
export function PartFrame({
  entity,
  x,
  y,
  w,
  h,
  r = 18,
  ports,
}: PartFrameProps) {
  const choice = PART_FRAME[entity];
  if (choice === "box") return <PartBox x={x} y={y} w={w} h={h} r={r} />;
  return (
    <ShapeBox
      shape={choice}
      bb={[x, y, w, h]}
      ports={ports ?? PART_ANCHORS[entity.split("/")[0]] ?? NO_PORTS}
    />
  );
}

const isFrame = (item: ReactNode): item is ReactElement<PartFrameProps> =>
  isValidElement(item) && item.type === PartFrame;

/**
 * A part scene's content: its `PartFrame` elements as they are, the
 * rest (the mechanisms) through `FrameClip` for the first frame's box and
 * anchors. Without a frame (`bb` not given either) nothing is clipped.
 */
export function Mechanisms({
  entity,
  bb,
  ports,
  children,
}: {
  entity: FramedPart;
  bb?: BBox;
  ports?: FramePorts;
  children: ReactNode;
}) {
  const items = Children.toArray(children);
  const frame = items.find(isFrame);
  const box: BBox | undefined =
    bb ??
    (frame
      ? [frame.props.x, frame.props.y, frame.props.w, frame.props.h]
      : undefined);
  return (
    <>
      {items.filter(isFrame)}
      {box ? (
        <FrameClip entity={entity} bb={box} ports={ports ?? frame?.props.ports}>
          {items.filter((item) => !isFrame(item))}
        </FrameClip>
      ) : (
        items.filter((item) => !isFrame(item))
      )}
    </>
  );
}
