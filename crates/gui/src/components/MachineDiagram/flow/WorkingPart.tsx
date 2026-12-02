/**
 * A part with live work on it: the step's own mechanism at work, an
 * overlay (seismograph for an agent, conveyor for a command or a typed
 * answer, the magazine for several runs) and a status line under the part.
 * Steps that wait (a gate, a parent on its children, a route, a run end)
 * keep their drawing and only say how long. It moves only while a run is
 * working or a card is riding in, and holds still under reduced motion.
 */
import { useEffect, useState, type ReactNode } from "react";
import type { BBox } from "../ChangeMark";
import { SvgText } from "../SvgText";
import { MACHINE_PARTS } from "../parts";
import { framePath, PART_ANCHORS, PART_FRAME } from "../parts/frames";
import { REGION_COUNT_SIZE } from "./extent";
import { partWorkView, type PartWork } from "./partWork";
import {
  busyWork,
  conveyor,
  magazine,
  mechanismWork,
  seismograph,
  type WorkingScene,
  type WorkingState,
} from "./workingOverlays";

/** Kinds whose own mechanism works, and the overlay each one takes. */
const WORKING_KINDS = {
  "inference step": seismograph,
  "execute step": conveyor,
  "structured step": conveyor,
} as const;
type WorkingKind = keyof typeof WORKING_KINDS;

const isWorkingKind = (kind: string): kind is WorkingKind =>
  Object.prototype.hasOwnProperty.call(WORKING_KINDS, kind);

/** Below the part, clear of its title and the overlays' strip. */
const STATUS_GAP = 50;

/** The frame outline the overlays follow: the part's shape or the box. */
function outlineOf(kind: WorkingKind, bb: BBox): string {
  const shape = PART_FRAME[kind];
  if (shape !== "box") return framePath(shape, bb, PART_ANCHORS[kind]);
  const [x, y, w, h] = bb;
  const r = 18;
  return `M${x + r} ${y}H${x + w - r}A${r} ${r} 0 0 1 ${x + w} ${y + r}V${y + h - r}A${r} ${r} 0 0 1 ${x + w - r} ${y + h}H${x + r}A${r} ${r} 0 0 1 ${x} ${y + h - r}V${y + r}A${r} ${r} 0 0 1 ${x + r} ${y}Z`;
}

interface Clock {
  /** Wall-clock time (epoch ms), for elapsed time. */
  readonly now: number;
  /** Seconds on a clock every part shares, so motion stays in phase. */
  readonly clock: number;
}

const readClock = (): Clock => ({
  now: Date.now(),
  clock: performance.now() / 1000,
});

/** Ticks every frame while `animating`, otherwise once a second for the text. */
function useTicks(animating: boolean, set: (c: Clock) => void) {
  useEffect(() => {
    if (animating) {
      let raf = requestAnimationFrame(function frame() {
        set(readClock());
        raf = requestAnimationFrame(frame);
      });
      return () => cancelAnimationFrame(raf);
    }
    const id = setInterval(() => set(readClock()), 1000);
    return () => clearInterval(id);
  }, [animating, set]);
}

/** The step's own mechanism at work. */
function mechanism(kind: WorkingKind, task: WorkingState, clock: number) {
  if (kind === "inference step") {
    // With no activity reported yet, the agent is not called quiet.
    const work = task.activity.length
      ? mechanismWork(task, clock)
      : { t: clock, pulse: 0, still: task.reduced };
    return MACHINE_PARTS["inference step"].draw(clock, {
      cl: [-10, 1e9],
      lights: [0, 0, 0, 0, 0, 0],
      work,
    });
  }
  const work = busyWork(task, clock);
  if (kind === "execute step")
    return MACHINE_PARTS["execute step"].draw(clock, {
      st: 1e9,
      crash: null,
      work,
    });
  return MACHINE_PARTS["structured step"].draw(work.still ? 0 : clock, {
    wait: work.still ? [1, 0] : [-10, 1e9],
    chk: [],
    lamps: [[], [], []],
  });
}

export function WorkingPart({
  kind,
  bb,
  work,
  base,
  reducedMotion,
  statusAt,
}: {
  kind: string;
  bb: BBox;
  work: PartWork;
  /** The part's own drawing, kept while nothing is working on it. */
  base: ReactNode;
  reducedMotion: boolean;
  /**
   * Where the status line starts: the live count's slot beside the part's
   * name, which the layout already keeps clear. Without one it is centred
   * under the part.
   */
  statusAt?: { x: number; y: number };
}) {
  const [{ now, clock }, setClock] = useState(readClock);
  const view = partWorkView(work, now, reducedMotion);
  useTicks(view.animating, setClock);
  const scene: WorkingScene | null = isWorkingKind(kind)
    ? { bb, outline: outlineOf(kind, bb), clock }
    : null;
  const task = view.tasks[0];
  const overlay = scene && isWorkingKind(kind) ? WORKING_KINDS[kind] : null;
  return (
    <g data-part-work={view.tasks.length ? "working" : "waiting"}>
      {task && isWorkingKind(kind) ? mechanism(kind, task, clock) : base}
      {scene &&
        overlay &&
        (view.single
          ? overlay(scene, task)
          : magazine(scene, view.crowd, overlay))}
      {statusAt ? (
        <SvgText
          x={statusAt.x}
          y={statusAt.y}
          runs={view.status}
          size={REGION_COUNT_SIZE}
        />
      ) : (
        <SvgText
          x={bb[0] + bb[2] / 2}
          y={bb[1] + bb[3] + STATUS_GAP}
          runs={view.status}
          size={REGION_COUNT_SIZE}
          align="center"
        />
      )}
    </g>
  );
}
