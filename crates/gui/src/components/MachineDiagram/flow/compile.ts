/**
 * The flow compiler: a validated spec → one diagram-level timeline per
 * arrangement (named arrangements, Before/After, or `current`). All parts share one clock: each
 * part gets its own `Timeline` (part space, evaluated by MachinePart with
 * `stateAt`), and cards travelling between parts ride the diagram's rail
 * layer, handed from part to part with a stable id. Beats carry
 * diagram-wide captions; markers record spawns, arrivals and checkpoints.
 *
 * The compiler only sequences steps and moves cards along rails; what a
 * verb does inside a part comes from the part registry.
 */
import type { RouteStyle } from "../route";
import type { ChangeMark, PartIdentity } from "../accessibility";
import type { BBox } from "../ChangeMark";
import type { StateRole } from "../palette";
import {
  FOOTPRINT_SCALE,
  PART_HEIGHT,
  PART_WIDTH,
  type Footprint,
} from "../partGeometry";
import { railBetween, route, type Point, type PortSide } from "../route";
import {
  apply,
  partTurn,
  turnSide,
  turnedSize,
  type FlowDirection,
} from "../orientation";
import { arrangeTurned } from "./turn";
import {
  seal,
  story,
  type Beat,
  type CardPayload,
  type CardSpec,
  type StoryDraft,
  type Timeline,
  type TimelineMarker,
} from "../timeline";
import { layoutBand, type DiagramBand } from "./band";
import { createFlowRegistry } from "./defaults";
import { FlowSpecErrors, type FlowSpecError } from "./errors";
import {
  CROSS_LABEL_SIZE,
  partExtent,
  railLabels,
  railLabelText,
  regionBox,
  regionContents,
  regionLabels,
  union,
  type Box,
} from "./extent";
import { own, withDefaults } from "./fields";
import { labelBox } from "./labelPlacement";
import {
  HELD,
  resolvePart,
  TOKEN_SHAPES,
  tokenCard,
  type AnyPartKind,
  type CompiledPartStep,
  type FlowRegistry,
  type PartWriter,
  type StageDef,
  type StepCard,
} from "./registry";
import {
  Arrangements,
  planOf,
  type PartReading,
  type Presence,
} from "./arrangements";
import type {
  ArrangementName,
  AttachmentSpec,
  CardDecl,
  FlowSpec,
  PartSpec,
  Position,
  StepSpec,
  TokenKind,
  WireChangeMark,
} from "./spec";
import { resolvedProps, validateFlowSpec } from "./validate";

/** The first beat starts 0.6 s in, as every gallery story does. */
export const STORY_LEAD = 0.6;

/** Pause between beats. */
export const BEAT_GAP = 0.3;

/** How long a caption-only beat holds. */
export const CAPTION_HOLD = 1.6;

/** The final beat stays readable before the 0.6 s loop fade (VL-06). */
export const END_HOLD = 2.4;

/** Gap between cells in the fallback row layout. */
export const LAYOUT_GAP = 40;

/**
 * Seconds for a card to travel a rail of `length` px on the thrown spring:
 * 0.45 s for a short hop up to 0.75 s across a full diagram (the prototype's
 * rails run 0.55 s for ~250–430 px, 0.7–0.8 s for ~800 px).
 */
export function railTravel(length: number): number {
  return 0.45 + 0.3 * Math.min(1, length / 900);
}

export type { Presence } from "./arrangements";
export { stepRuns } from "./arrangements";

export interface DiagramPort {
  readonly name: string;
  /** Part space: the side the drawing puts it on (see `portFacing`). */
  readonly side: PortSide;
  /** Diagram space. */
  readonly x: number;
  readonly y: number;
  /** Part space. */
  readonly local: Point;
  readonly dashed: boolean;
}

export type DrillTarget =
  | { readonly kind: "inline"; readonly flow: CompiledFlow }
  | { readonly kind: "artifact"; readonly artifact: string };

export interface DiagramPart {
  readonly labels?: import("../partLabels").PartLabels;
  readonly id: string;
  readonly kind: string;
  readonly identity: PartIdentity;
  readonly footprint: Footprint;
  readonly scale: number;
  /**
   * Top-left of the part's cell in diagram space: 640×400, or 400×640 when
   * the flow runs down or up.
   */
  readonly position: Position;
  /** Flow direction the part is drawn turned for; absent: right. */
  readonly direction?: FlowDirection;
  /** Turned flows only: top-left of the canonical (left-to-right) cell. */
  readonly cell?: Position;
  readonly positioned: "given" | "layout";
  readonly bb: BBox;
  readonly overhang?: number;
  readonly status: AnyPartKind["status"];
  /** Hide execution status in static topology, including accessible announcements. */
  readonly neutral?: boolean;
  /** Mark drawn in this arrangement (the baseline draws everything unchanged). */
  readonly change: ChangeMark;
  readonly changeNote?: string;
  /** Marked ports by name (none in the baseline). */
  readonly portChanges: Readonly<
    Record<string, Exclude<ChangeMark, "unchanged">>
  >;
  /** Marked stages (none in the baseline). */
  readonly stageMarks: readonly DiagramStageMark[];
  readonly presence: Presence;
  readonly state: unknown;
  readonly steps: readonly CompiledPartStep[];
  readonly props: Readonly<Record<string, unknown>>;
  readonly ports: Readonly<Record<string, DiagramPort>>;
  /** The part's own timeline on the shared clock, in part space. */
  readonly timeline: Timeline;
  readonly attachments: readonly AttachmentSpec[];
  readonly drill?: DrillTarget;
}

export interface DiagramRail extends RouteStyle {
  readonly id: string;
  readonly from: { readonly part: string; readonly port: string };
  readonly to: { readonly part: string; readonly port: string };
  /** Orthogonal polyline in diagram space (pass to `route` / `Wire`). */
  readonly points: readonly Point[];
  readonly label?: string;
  /** Centre of the label (and change glyph) when auto-layout placed it. */
  readonly labelAt?: Point;
  readonly conditional: boolean;
  readonly change: WireChangeMark;
  readonly presence: Presence;
  readonly attachments: readonly AttachmentSpec[];
}

/** A boundary around parts, drawn as a faint filled tone (spec `regions`). */
export interface DiagramRegion {
  readonly liveHeader?: boolean;
  readonly id: string;
  readonly label?: string;
  readonly parts: readonly string[];
  /** Top-left and size in diagram space; the same in every arrangement. */
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
}

export interface CompiledCard {
  readonly id: string;
  readonly token: TokenKind;
  readonly label: string;
  readonly payload?: CardPayload;
  readonly attachments: readonly AttachmentSpec[];
}

/** A marked story step, listed on its beat outside the baseline. */
export interface BeatChange {
  readonly part: string;
  readonly verb: string;
  readonly change: Exclude<ChangeMark, "unchanged">;
  /** "<part label> · <verb>", e.g. "worker · retry". */
  readonly label: string;
}

export interface CompiledBeat extends Beat {
  readonly attachments: readonly AttachmentSpec[];
  /** Phased flows: the phase the beat is in (the same in every phase's timeline). */
  readonly phase?: ArrangementName;
  /** Marked steps of the beat (and of uncaptioned beats it continues); none in the baseline. */
  readonly changes: readonly BeatChange[];
}

/** A stage's change mark in part space (StageDef plus the mark). */
export interface DiagramStageMark extends StageDef {
  readonly change: Exclude<ChangeMark, "unchanged">;
}

export interface DiagramTimeline {
  readonly arrangement: ArrangementName;
  /** Flow direction; absent: right. */
  readonly direction?: FlowDirection;
  readonly period: number;
  readonly width: number;
  readonly height: number;
  readonly parts: readonly DiagramPart[];
  readonly rails: readonly DiagramRail[];
  readonly regions: readonly DiagramRegion[];
  /** Cards on rails between parts, in diagram space; beats as captions. */
  readonly travel: Timeline;
  readonly beats: readonly CompiledBeat[];
  /** Every marker of every part plus rail arrivals, sorted by time. */
  readonly markers: readonly TimelineMarker[];
  /** Marker counts by kind, e.g. `{ spawn: 4, close: 4 }`. */
  readonly counts: Readonly<Record<string, number>>;
  /**
   * `[start, end)` of each story beat with an id, in seconds: from its start
   * to the next captioned beat's (the period after the last). A beat that
   * does not happen in this arrangement has none.
   */
  readonly beatWindows: Readonly<Record<string, readonly [number, number]>>;
  /** The strip under the diagram (spec `band`), below everything else. */
  readonly band?: DiagramBand;
}

export interface CompiledFlow {
  readonly version: number;
  readonly title?: string;
  /** Flow direction; absent: right. */
  readonly direction?: FlowDirection;
  /**
   * One per arrangement in spec order: the named arrangements, `[before,
   * after]` for a spec with change marks, otherwise `[current]`.
   */
  readonly arrangements: readonly DiagramTimeline[];
  /** The arrangement the others are marked against. */
  readonly baseline: ArrangementName;
  /** What the player calls each arrangement, by name. */
  readonly labels: Readonly<Record<ArrangementName, string>>;
  /**
   * The arrangements are phases: the story moves through them in order, the
   * current beat's phase is the one shown, and each is marked against the
   * phase before it.
   */
  readonly phased: boolean;
  readonly cards: Readonly<Record<string, CompiledCard>>;
  readonly attachments: readonly AttachmentSpec[];
}

export type CompileResult =
  | { readonly ok: true; readonly flow: CompiledFlow }
  | { readonly ok: false; readonly errors: readonly FlowSpecError[] };

export interface LayoutPart {
  readonly id: string;
  readonly kind: string;
  readonly scale: number;
  /** Cell size in diagram space. */
  readonly width: number;
  readonly height: number;
  readonly position?: Position;
}

export interface LayoutRail {
  readonly id: string;
  readonly from: string;
  readonly to: string;
}

/** A rail routed by a layout: points from port to port, and its label centre. */
export interface RailRoute extends RouteStyle {
  readonly points: readonly Point[];
  readonly labelAt?: Point;
}

/** One diagram level's layout: positions for unplaced parts, optional rail routes. */
export interface LevelLayout {
  readonly positions: Readonly<Record<string, Position>>;
  /** Rails without a route are drawn with `railBetween` their ports. */
  readonly routes?: Readonly<Record<string, RailRoute>>;
  readonly directions?: Readonly<Record<string, FlowDirection>>;
  readonly regions?: Readonly<Record<string, Box>>;
}

/**
 * Fills in positions for parts without one. Called once per diagram level;
 * `path` names the parts drilled into to reach it (`[]` at the top). The
 * same result places every arrangement, so they all share it.
 */
export type LayoutFn = (
  parts: readonly LayoutPart[],
  rails: readonly LayoutRail[],
  path: readonly string[]
) => LevelLayout;

/** Fallback layout: unplaced parts in one row after the placed ones, rail-centred. */
export const rowLayout: LayoutFn = (parts) => {
  const out: Record<string, Position> = {};
  let x = 0;
  for (const p of parts)
    if (p.position) x = Math.max(x, p.position.x + p.width + LAYOUT_GAP);
  const rowH = Math.max(...parts.map((p) => p.height));
  for (const p of parts) {
    if (p.position) continue;
    out[p.id] = { x, y: (rowH - p.height) / 2 };
    x += p.width + LAYOUT_GAP;
  }
  return { positions: out };
};

export interface CompileOptions {
  registry?: FlowRegistry;
  layout?: LayoutFn;
}

/** Validate and compile a parsed spec. */
export function compileFlow(
  input: unknown,
  o: CompileOptions = {}
): CompileResult {
  const registry = o.registry ?? createFlowRegistry();
  const errors = validateFlowSpec(input, registry);
  if (errors.length) return { ok: false, errors };
  const spec = input as FlowSpec;
  const runtime: FlowSpecError[] = [];
  const flow = build(spec, registry, o.layout ?? rowLayout, runtime, "", []);
  return runtime.length ? { ok: false, errors: runtime } : { ok: true, flow };
}

/** Like `compileFlow`, but throws `FlowSpecErrors`. */
export function compileFlowOrThrow(
  input: unknown,
  o: CompileOptions = {}
): CompiledFlow {
  const r = compileFlow(input, o);
  if (!r.ok) throw new FlowSpecErrors(r.errors);
  return r.flow;
}

/** The arrangements a (validated) spec compiles to, in order. */
export function arrangementsOf(spec: FlowSpec): ArrangementName[] {
  return [...planOf(spec).names];
}

function leftToRightOnly(
  { directions = {}, regions = {} }: LevelLayout,
  direction: FlowDirection
): Required<Pick<LevelLayout, "directions" | "regions">> {
  return direction === "right"
    ? { directions, regions }
    : { directions: {}, regions: {} };
}

function build(
  spec: FlowSpec,
  registry: FlowRegistry,
  layout: LayoutFn,
  errors: FlowSpecError[],
  root: string,
  path: readonly string[]
): CompiledFlow {
  const defs = new Map(
    spec.parts.map((p) => [p.id, registry.parts.get(p.kind)!])
  );
  const plan = new Arrangements(spec, (p, o) =>
    resolvedProps(defs.get(p.id)!, p.props, o?.props)
  );
  // Detail labels are hidden below scale 1. If any arrangement is neutral,
  // keep the part full-size in every arrangement: labels stay readable and the
  // shared layout never changes cell size during mode toggles. Pure legacy
  // flows retain footprint defaults, and explicit scale always wins.
  const scaleOf = (p: PartSpec) => {
    if (p.scale !== undefined) return p.scale;
    const def = defs.get(p.id)!;
    const neutral = plan.plan.names.some(
      (a) =>
        resolvePart(
          def,
          resolvedProps(def, p.props, plan.part(p, a).override?.props)
        ).neutral
    );
    return neutral ? 1 : FOOTPRINT_SCALE[def.footprint];
  };
  const layoutParts: LayoutPart[] = spec.parts.map((p) => ({
    id: p.id,
    kind: p.kind,
    scale: scaleOf(p),
    width: PART_WIDTH * scaleOf(p),
    height: PART_HEIGHT * scaleOf(p),
    position: p.position,
  }));
  const placed = layout(
    layoutParts,
    (spec.rails ?? []).map((r) => ({
      id: r.id,
      from: r.from.slice(0, r.from.lastIndexOf(".")),
      to: r.to.slice(0, r.to.lastIndexOf(".")),
    })),
    path
  );
  const positions = new Map(
    spec.parts.map((p) => [
      p.id,
      p.position ?? placed.positions[p.id] ?? { x: 0, y: 0 },
    ])
  );
  const routes = placed.routes ?? {};
  const drills = new Map<string, DrillTarget>();
  spec.parts.forEach((p, i) => {
    if (!p.drill) return;
    drills.set(
      p.id,
      "artifact" in p.drill
        ? { kind: "artifact", artifact: p.drill.artifact }
        : {
            kind: "inline",
            flow: build(
              p.drill.spec,
              registry,
              layout,
              errors,
              `${root}parts[${i}].drill.spec.`,
              [...path, p.id]
            ),
          }
    );
  });
  const cards = Object.fromEntries(
    (spec.cards ?? []).map((c) => [
      c.id,
      {
        id: c.id,
        token: c.token,
        label: c.label ?? c.id,
        ...(c.payload ? { payload: c.payload } : {}),
        attachments: c.attachments ?? [],
      },
    ])
  );
  const direction = spec.direction ?? "right";
  const sized = leftToRightOnly(placed, direction);
  const arrangeAt = (
    at: ReadonlyMap<string, Position>,
    rs: Readonly<Record<string, RailRoute>>,
    errs: FlowSpecError[]
  ) =>
    plan.plan.names.map((a) =>
      arrange(
        spec,
        plan,
        a,
        defs,
        at,
        rs,
        scaleOf,
        drills,
        errs,
        root,
        direction,
        sized.directions,
        positions
      )
    );
  const arranged =
    direction === "right"
      ? arrangeAt(positions, routes, errors)
      : arrangeTurned({
          direction,
          cells: positions,
          scales: new Map(spec.parts.map((p) => [p.id, scaleOf(p)])),
          routes,
          regions: spec.regions ?? [],
          arrange: (at, rs, measuring) =>
            arrangeAt(at, rs, measuring ? [] : errors),
        });
  return {
    version: spec.version,
    ...(spec.title ? { title: spec.title } : {}),
    ...(direction !== "right" ? { direction } : {}),
    arrangements: withRegions(arranged, spec, plan.plan.phased, sized.regions),
    baseline: plan.plan.baseline,
    labels: plan.plan.labels,
    phased: plan.plan.phased,
    cards,
    attachments: spec.attachments ?? [],
  };
}

interface PartRun {
  readonly spec: PartSpec;
  readonly reading: PartReading;
  readonly def: AnyPartKind;
  readonly props: Record<string, unknown>;
  readonly state: unknown;
  readonly presence: Presence;
  readonly draft: StoryDraft;
  readonly markers: TimelineMarker[];
  readonly steps: CompiledPartStep[];
}

interface CardRun {
  readonly decl: CardDecl;
  /** Current token kind; a verb can change it while the id stays. */
  token: TokenKind;
  at: string | null;
  /** Port the last verb sent the card out by; the next rail must leave from it. */
  exit: string | null;
  role: StateRole;
  consumed: boolean;
}

function arrange(
  spec: FlowSpec,
  plan: Arrangements,
  a: ArrangementName,
  defs: Map<string, AnyPartKind>,
  positions: ReadonlyMap<string, Position>,
  routes: Readonly<Record<string, RailRoute>>,
  scaleOf: (p: PartSpec) => number,
  drills: Map<string, DrillTarget>,
  errors: FlowSpecError[],
  root: string,
  direction: FlowDirection,
  directions: Readonly<Record<string, FlowDirection>>,
  /** Canonical cells (the same as `positions` left to right). */
  cells: ReadonlyMap<string, Position>
): DiagramTimeline {
  const turned = direction !== "right";
  const directionOf = (pid: string) => own(directions, pid) ?? direction;
  const { phased } = plan.plan;
  /**
   * Where the beat being compiled runs: its phase in a phased spec, whose
   * steps every phase's timeline replays so cards are where the story left
   * them; otherwise `a`. Only that phase reports a step's errors.
   */
  let at: ArrangementName = a;
  const fail = (path: string, message: string) => {
    if (at !== a) return;
    errors.push({
      path: root + path,
      message:
        a === "current"
          ? message
          : `${message} (in the ${a} ${phased ? "phase" : "arrangement"})`,
    });
  };

  /* parts */
  const runs = new Map<string, PartRun>();
  for (const p of spec.parts) {
    const base = defs.get(p.id)!;
    const reading = plan.part(p, a);
    const props = resolvedProps(base, p.props, reading.override?.props);
    const def = resolvePart(base, props);
    runs.set(p.id, {
      spec: p,
      reading,
      def,
      props,
      state: def.init?.(props) ?? {},
      presence: reading.presence,
      draft: story(0),
      markers: [],
      steps: [],
    });
  }
  const portAt = (pid: string, port: string): DiagramPort => {
    const run = runs.get(pid)!;
    const pd = run.def.ports[port];
    const pos = positions.get(pid)!;
    const s = scaleOf(run.spec);
    const [lx, ly] = apply(partTurn(directionOf(pid)), [pd.x, pd.y]);
    return {
      name: port,
      side: pd.side,
      x: pos.x + lx * s,
      y: pos.y + ly * s,
      local: [pd.x, pd.y],
      dashed: pd.dashed ?? false,
    };
  };

  /* rails */
  const split = (end: string) => {
    const i = end.lastIndexOf(".");
    return { part: end.slice(0, i), port: end.slice(i + 1) };
  };
  /** A rail end as drawn: diagram position and the side it faces. */
  const facing = (end: { part: string; port: string }) => {
    const p = portAt(end.part, end.port);
    return { ...p, side: turnSide(directionOf(end.part), p.side) };
  };
  const rails = new Map<string, DiagramRail>();
  const railTokens = new Map<string, readonly TokenKind[]>();
  for (const r of spec.rails ?? []) {
    const from = split(r.from);
    const to = split(r.to);
    const accepts = runs.get(to.part)!.def.ports[to.port].tokens;
    railTokens.set(
      r.id,
      runs
        .get(from.part)!
        .def.ports[from.port].tokens.filter((k) => accepts.includes(k))
    );
    const { presence, change } = plan.rail(r, a, [
      runs.get(from.part)!.presence,
      runs.get(to.part)!.presence,
    ]);
    const routed = routes[r.id];
    rails.set(r.id, {
      id: r.id,
      from,
      to,
      points: routed
        ? // A laid-out route ends exactly on the ports as placed here.
          [
            [portAt(from.part, from.port).x, portAt(from.part, from.port).y],
            ...routed.points.slice(1, -1),
            [portAt(to.part, to.port).x, portAt(to.part, to.port).y],
          ]
        : railBetween(facing(from), facing(to)),
      ...(r.label ? { label: r.label } : {}),
      ...(routed?.jumps?.length ? { jumps: routed.jumps } : {}),
      ...(routed?.cornerRadii ? { cornerRadii: routed.cornerRadii } : {}),
      ...(routed?.labelAt ? { labelAt: routed.labelAt } : {}),
      conditional: r.conditional ?? false,
      change,
      presence,
      attachments: r.attachments ?? [],
    });
  }

  /* cards */
  const cardRuns = new Map<string, CardRun>(
    (spec.cards ?? []).map((c) => [
      c.id,
      {
        decl: c,
        token: c.token,
        at: c.origin ?? null,
        exit: null,
        role: TOKEN_SHAPES[c.token].role,
        consumed: false,
      },
    ])
  );
  const stepCard = (c: CardRun): StepCard => ({
    id: c.decl.id,
    token: c.token,
    label: c.decl.label ?? c.decl.id,
    ...(c.decl.payload ? { payload: c.decl.payload } : {}),
    role: c.role,
  });

  const travel = story(0);
  const arrivals: Omit<TimelineMarker, "order">[] = [];
  const beats: CompiledBeat[] = [];
  /** Story beats that happen in this arrangement, in order. */
  const happened: { id?: string; start: number; captioned: boolean }[] = [];

  const writer = (run: PartRun, card: StepCard | undefined): PartWriter => ({
    card: (c: CardSpec) => {
      run.draft.cards.push(c);
    },
    carry: (legs, born, dies, o = {}) => {
      if (!card)
        throw new Error(
          `${run.def.kind}: a verb carried a card but its step has none`
        );
      const { role, ...rest } = o;
      const first = legs[0];
      const c = tokenCard(card, role ?? card.role, legs, born, dies, {
        tags: [
          [
            card.label,
            born + 0.02,
            born + Math.max(0.3, (first?.[2] ?? 0.4) * 0.8),
          ],
        ],
        ...rest,
      });
      run.draft.cards.push(c);
      return c;
    },
    note: (t, text, role = "dim") => {
      run.draft.notes.push([t, text, role]);
    },
    marker: (m) => {
      run.markers.push({ ...m, part: run.spec.id });
    },
    end: (id, t) => {
      const cs = run.draft.cards;
      for (let i = cs.length - 1; i >= 0; i--) {
        if (cs[i].id === id && cs[i].dies >= HELD) {
          cs[i] = { ...cs[i], dies: t };
          return;
        }
      }
    },
  });

  let clock = STORY_LEAD;
  (spec.story ?? []).forEach((beat, b) => {
    const bp = `story[${b}]`;
    at = plan.phaseOf(b) ?? a;
    const caption = plan.caption(beat.caption, at);
    const beatStart = clock;
    let groupStart = clock;
    let groupEnd = clock;
    let ran = 0;
    const changes: BeatChange[] = (beat.steps ?? []).flatMap((s) => {
      const change = plan.stepMark(s, at);
      return change === "unchanged"
        ? []
        : [
            {
              part: s.part,
              verb: s.verb,
              change,
              label: `${runs.get(s.part)!.spec.label ?? runs.get(s.part)!.def.kind} · ${s.verb}`,
            },
          ];
    });
    (beat.steps ?? []).forEach((step: StepSpec, k) => {
      const sp = `${bp}.steps[${k}]`;
      if (!plan.runs(step, at)) return;
      const run = runs.get(step.part)!;
      const rail = step.via ? rails.get(step.via)! : undefined;
      // A phase's timeline replays other phases' beats on parts it does not
      // draw; membership in the beat's own phase decides.
      if (
        !phased &&
        (run.presence !== "live" || (rail && rail.presence !== "live"))
      )
        return;
      const c = step.card ? cardRuns.get(step.card)! : undefined;
      if (c?.consumed) {
        fail(`${sp}.card`, `card "${c.decl.id}" has already ended`);
        return;
      }
      let t = (step.with ? groupStart : groupEnd) + (step.delay ?? 0);
      const start = t;
      if (rail && c) {
        if (c.at !== rail.from.part) {
          fail(
            `${sp}.via`,
            c.at === null
              ? `card "${c.decl.id}" has not been placed yet; rail "${rail.id}" starts at "${rail.from.part}" (give the card an origin or an earlier step there)`
              : `card "${c.decl.id}" is at "${c.at}", but rail "${rail.id}" starts at "${rail.from.part}"`
          );
          return;
        }
        if (c.exit !== null && c.exit !== rail.from.port) {
          fail(
            `${sp}.via`,
            `card "${c.decl.id}" left ${c.at} by its ${c.exit} port, but rail "${rail.id}" starts at ${c.at}.${rail.from.port}`
          );
          return;
        }
        const carries = railTokens.get(rail.id)!;
        if (!carries.includes(c.token)) {
          fail(
            `${sp}.card`,
            `card "${c.decl.id}" is a ${c.token}; rail "${rail.id}" carries ${carries.join(", ")}`
          );
          return;
        }
        const r = route(rail.points, undefined, rail);
        const d = railTravel(r.length);
        travel.cards.push(
          tokenCard(stepCard(c), c.role, [[r, t, d]], t, t + d + 0.02, {
            tags: [[c.decl.label ?? c.decl.id, t + 0.02, t + d * 0.7]],
          })
        );
        t += d;
        arrivals.push({
          t,
          kind: "arrival",
          label: `${c.decl.label ?? c.decl.id} → ${step.part}`,
          part: step.part,
          card: c.decl.id,
          rail: rail.id,
          ...(c.decl.payload?.eventTime !== undefined
            ? { eventTime: c.decl.payload.eventTime }
            : {}),
        });
        c.at = step.part;
        c.exit = null;
      } else if (c) {
        if (c.at !== null && c.at !== step.part) {
          fail(
            `${sp}.card`,
            `card "${c.decl.id}" is at "${c.at}"; travel a rail (via) to bring it to "${step.part}"`
          );
          return;
        }
        c.at = step.part;
      }
      const verb = run.def.verbs[step.verb];
      if (c && verb.tokens && !verb.tokens.includes(c.token)) {
        fail(
          `${sp}.card`,
          `${run.def.kind} verb "${step.verb}" takes ${verb.tokens.join(", ")}; card "${c.decl.id}" is a ${c.token}`
        );
        return;
      }
      const sc = c ? stepCard(c) : undefined;
      const args = withDefaults(step.args, verb.args ?? {});
      const outcome =
        verb.compile({
          t,
          arrangement: a,
          part: {
            id: run.spec.id,
            kind: run.def.kind,
            label: run.spec.label ?? run.def.kind,
            props: run.props,
          },
          state: run.state,
          ...(sc ? { card: sc } : {}),
          ...(rail ? { entry: rail.to.port } : {}),
          args,
          out: writer(run, sc),
          port: (name: string) => {
            const pd = run.def.ports[name];
            return [pd.x, pd.y] as const;
          },
        }) ?? {};
      const end = t + (outcome.duration ?? verb.duration);
      run.steps.push({
        verb: step.verb,
        t,
        end,
        args,
        outcome,
        ...(sc ? { card: sc } : {}),
        ...(rail ? { entry: rail.to.port } : {}),
      });
      if (c) {
        if (outcome.role) c.role = outcome.role;
        if (outcome.token) c.token = outcome.token;
        c.exit = outcome.exit ?? null;
        if (outcome.consumed) {
          c.consumed = true;
          c.at = null;
        }
      }
      if (step.checkpoint)
        run.markers.push({
          t: end,
          kind: "checkpoint",
          label: step.checkpoint,
          part: step.part,
          ...(c ? { card: c.decl.id } : {}),
        });
      groupStart = start;
      groupEnd = Math.max(groupEnd, end);
      ran++;
    });
    // A beat without a caption in this arrangement continues the previous one.
    if (caption !== undefined)
      beats.push({
        t: beatStart,
        caption,
        ...(beat.id ? { id: beat.id } : {}),
        story: b,
        attachments: beat.attachments ?? [],
        changes,
        ...(phased ? { phase: at } : {}),
      });
    else if (changes.length > 0 && beats.length > 0) {
      const last = beats[beats.length - 1];
      beats[beats.length - 1] = {
        ...last,
        changes: [...last.changes, ...changes],
      };
    }
    if (ran === 0 && caption === undefined) return;
    happened.push({
      ...(beat.id ? { id: beat.id } : {}),
      start: beatStart,
      captioned: caption !== undefined,
    });
    clock = groupEnd + (beat.hold ?? (ran ? BEAT_GAP : CAPTION_HOLD));
  });

  // Arrival order per part follows arrival time (ties keep step order).
  const arrived = new Map<string, number>();
  const travelMarkers: TimelineMarker[] = [...arrivals]
    .sort((x, y) => x.t - y.t)
    .map((m) => {
      const order = (arrived.get(m.part!) ?? 0) + 1;
      arrived.set(m.part!, order);
      return { ...m, order };
    });

  const period = clock + END_HOLD;
  // A beat's window runs until the next caption replaces the one showing.
  const beatWindows: Record<string, readonly [number, number]> = {};
  happened.forEach((h, i) => {
    if (!h.id) return;
    const next = happened.slice(i + 1).find((n) => n.captioned);
    beatWindows[h.id] = [h.start, next ? next.start : period];
  });
  const finishDraft = (d: StoryDraft): Timeline => {
    d.period = period;
    d.cards = d.cards.map((c) => (c.dies >= HELD ? { ...c, dies: period } : c));
    return seal(d);
  };
  const plainBeats: Beat[] = beats.map(({ t, caption, id, story }) => ({
    t,
    caption,
    ...(id ? { id } : {}),
    story,
  }));

  const parts: DiagramPart[] = spec.parts.map((p) => {
    const run = runs.get(p.id)!;
    const s = scaleOf(p);
    const { change, changeNote, portChanges, stageChanges } = run.reading;
    const tl = finishDraft(run.draft);
    const drill = drills.get(p.id);
    const partDirection = directionOf(p.id);
    return {
      id: p.id,
      kind: p.kind,
      identity: { name: p.label ?? p.kind, job: p.job ?? run.def.job },
      ...(spec.labels || p.labels
        ? { labels: { ...spec.labels, ...p.labels } }
        : {}),
      footprint: run.def.footprint,
      scale: s,
      position: positions.get(p.id)!,
      ...(partDirection !== "right" ? { direction: partDirection } : {}),
      ...(turned ? { cell: cells.get(p.id)! } : {}),
      positioned: p.position ? "given" : "layout",
      bb: run.def.bb,
      ...(run.def.overhang ? { overhang: run.def.overhang } : {}),
      status: run.def.status,
      ...(run.def.neutral ? { neutral: true } : {}),
      change,
      ...(changeNote ? { changeNote } : {}),
      portChanges: portChanges as DiagramPart["portChanges"],
      stageMarks:
        Object.keys(stageChanges).length === 0 || !run.def.stages
          ? []
          : run.def.stages(run.props).flatMap((st: StageDef) => {
              const mark = own(stageChanges, st.name);
              return mark && mark !== "unchanged"
                ? [{ ...st, change: mark }]
                : [];
            }),
      presence: run.presence,
      props: run.props,
      state: run.state,
      steps: [...run.steps].sort((x, y) => x.t - y.t),
      ports: Object.fromEntries(
        Object.keys(run.def.ports).map((n) => [n, portAt(p.id, n)])
      ),
      timeline: {
        ...tl,
        gates:
          run.presence === "live" ? (run.def.gates?.(run.props) ?? []) : [],
        beats: plainBeats,
        markers: [...run.markers].sort((x, y) => x.t - y.t),
      },
      attachments: p.attachments ?? [],
      ...(drill ? { drill } : {}),
    };
  });

  const markers = [
    ...travelMarkers,
    ...[...runs.values()].flatMap((r) => r.markers),
  ].sort((x, y) => x.t - y.t);
  const counts: Record<string, number> = {};
  for (const m of markers) counts[m.kind] = (counts[m.kind] ?? 0) + 1;
  const cellSize = (p: DiagramPart) =>
    turnedSize(p.direction ?? "right", p.scale);
  const width = Math.max(
    ...parts.map((p) =>
      Math.max(p.position.x + cellSize(p)[0], partExtent(p).x1)
    )
  );
  const height = Math.max(
    ...parts.map((p) =>
      Math.max(p.position.y + cellSize(p)[1], partExtent(p).y1)
    )
  );

  return {
    arrangement: a,
    ...(turned ? { direction } : {}),
    period,
    width,
    height,
    parts,
    rails: [...rails.values()],
    regions: [],
    travel: {
      ...finishDraft(travel),
      beats: plainBeats,
      markers: travelMarkers,
    },
    beats,
    markers,
    counts,
    beatWindows,
  };
}

/**
 * Frame each region around its parts and inner rails in every arrangement at once,
 * unless the layout sized it, so a region does not move when the toggle changes
 * a status line, grow the canvas to hold regions, rail routes and their labels,
 * and lay the band out below all of it.
 */
function withRegions(
  arranged: readonly DiagramTimeline[],
  spec: FlowSpec,
  phased: boolean,
  sized: Readonly<Record<string, Box>>
): DiagramTimeline[] {
  const regionOf = new Map(
    (spec.regions ?? []).flatMap((g) =>
      g.parts.map((id) => [id, g.id] as const)
    )
  );
  const grouped = new Set(regionOf.keys());
  const canvasLabels = (rail: DiagramRail) => {
    const from = regionOf.get(rail.from.part);
    const to = regionOf.get(rail.to.part);
    const text = railLabelText(rail);
    if (from && to && from !== to && rail.labelAt && text)
      return [labelBox(rail.labelAt, text, CROSS_LABEL_SIZE)];
    return railLabels(rail);
  };

  const regions: DiagramRegion[] = (spec.regions ?? []).map((g) => {
    const box =
      own(sized, g.id) ??
      regionBox(arranged.flatMap((d) => regionContents(d, g.parts, grouped)));
    return {
      id: g.id,
      ...(g.liveHeader ? { liveHeader: true } : {}),
      ...(g.label ? { label: g.label } : {}),
      parts: g.parts,
      x: box.x0,
      y: box.y0,
      width: box.x1 - box.x0,
      height: box.y1 - box.y0,
    };
  });
  // One canvas for every arrangement, so they all line up.
  const all = union([
    ...arranged.flatMap((d) => [
      { x0: 0, y0: 0, x1: d.width, y1: d.height },
      ...d.rails.flatMap((r) => [
        ...r.points.map(([x, y]) => ({ x0: x, y0: y, x1: x, y1: y })),
        ...canvasLabels(r),
      ]),
    ]),
    ...regions.flatMap((g) => [
      { x0: g.x, y0: g.y, x1: g.x + g.width, y1: g.y + g.height },
      ...regionLabels(g),
    ]),
  ]);
  if (!spec.band)
    return arranged.map((d) => ({
      ...d,
      regions,
      width: all.x1,
      height: all.y1,
    }));
  // The band's left edge lines up with the leftmost drawn element.
  const left = union([
    ...arranged.flatMap((d) =>
      d.parts.filter((p) => p.presence !== "absent").map(partExtent)
    ),
    ...regions.map((g) => ({ x0: g.x, y0: g.y, x1: g.x, y1: g.y })),
  ]).x0;
  const bands = layoutBand(
    spec.band,
    arranged.map((d) => ({
      arrangement: d.arrangement,
      markers: d.markers,
      windows: new Map(Object.entries(d.beatWindows)),
    })),
    { ...all, x0: left },
    // Every phase's timeline runs the whole story: one count, not one per phase.
    { footnotePerArrangement: !phased }
  );
  return arranged.map((d, i) => ({
    ...d,
    regions,
    band: bands[i],
    width: bands[i].x1,
    height: bands[i].y1,
  }));
}

/** The diagram timeline for one arrangement. */
export function arrangement(
  flow: CompiledFlow,
  name: ArrangementName
): DiagramTimeline | undefined {
  return flow.arrangements.find((d) => d.arrangement === name);
}

/**
 * The arrangement a player shows first: the first one marked against the
 * baseline (After, option A); for phases the first phase, where the story starts.
 */
export const firstShown = (flow: CompiledFlow): DiagramTimeline | undefined =>
  (!flow.phased &&
    flow.arrangements.find((a) => a.arrangement !== flow.baseline)) ||
  flow.arrangements[0];

/** Where a card is at `t`: on a rail (travel layer) or inside a part. */
export function cardTrack(
  d: DiagramTimeline,
  id: string
): {
  readonly layer: "rail" | string;
  readonly born: number;
  readonly dies: number;
}[] {
  const out: { layer: string; born: number; dies: number }[] = [];
  for (const c of d.travel.cards)
    if (c.id === id) out.push({ layer: "rail", born: c.born, dies: c.dies });
  for (const p of d.parts)
    for (const c of p.timeline.cards)
      if (c.id === id) out.push({ layer: p.id, born: c.born, dies: c.dies });
  return out.sort((x, y) => x.born - y.born);
}
