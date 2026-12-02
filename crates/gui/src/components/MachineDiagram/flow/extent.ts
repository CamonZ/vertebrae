/**
 * Where a compiled diagram draws its text and frames, in diagram space, as
 * boxes estimated from the renderers (MachinePart, ChangeMark, StatusLine,
 * Wire, FlowDiagram). Auto-layout sizes each part's node from its extent so
 * neighbouring labels cannot collide, and tests check the laid-out pictures
 * with the same boxes. Monospace text is estimated at 0.6 em per character
 * and 1.2 em per line.
 */
import type {
  DiagramPart,
  DiagramRail,
  DiagramRegion,
  DiagramTimeline,
} from "./compile";
import type { Point } from "../route";
import { placedLabels } from "../partLabels";
import { LINE_EM, textBox, textWidth, type Box } from "./measure";
import {
  apply,
  applyBox,
  besideAxis,
  invert,
  partTurn,
  tabAnchor,
  titleAnchors,
  transposes,
  turnStatus,
  turnedLabelGeometry,
  type FlowDirection,
} from "../orientation";
import {
  BAND_CHIP_HEIGHT,
  BAND_FOOTNOTE_SIZE,
  BAND_HEADING_SIZE,
  BAND_METER_RING,
  BAND_NAME_SIZE,
  headingWidth,
  meterCountText,
  meterCountX,
  ringX,
  rowLine,
  type DiagramBand,
} from "./band";

export type LabelKind =
  | "title"
  | "note"
  | "aka"
  | "status"
  | "tab"
  | "name"
  | "rail"
  | "mark"
  | "region"
  | "band"
  | "chip"
  | "meter";

export { CHAR_EM, LINE_EM, textBox, textWidth, type Box } from "./measure";

export interface LabelBox extends Box {
  readonly kind: LabelKind;
  /** Part, rail or region id the label belongs to. */
  readonly owner: string;
  readonly text: string;
}

/** Hover/focus ring padding around a frame (MachinePart RING_PAD). */
export const RING_PAD = 14;
/** Rail label size and its offset under the rail (Wire). */
export const RAIL_LABEL_SIZE = 18;
/** Labels of rails between regions of a composite layout (workflow handoffs). */
export const CROSS_LABEL_SIZE = 26;
export const RAIL_LABEL_DY = 22;
/** Name drawn above a part cell under full scale (FlowDiagram). */
export const NAME_SIZE = 20;
export const NAME_DY = 12;
/** Room inside a region's filled frame around its parts and inner rails. */
export const REGION_PAD = 24;
/** The lane above a region's filled frame that holds its name and counts. */
export const REGION_NAME = 50;
/** Everything a region reserves above its contents: name lane, then padding. */
export const REGION_HEAD = REGION_NAME + REGION_PAD;
/** A region's name lines up with its frame's left edge. */
const REGION_LABEL_INSET = 4;
/** A workflow frame's name reads above its parts' names (NAME_SIZE). */
export const REGION_LABEL_SIZE = 22;
/** The live-count line under a region name keeps the smaller data size. */
export const REGION_COUNT_SIZE = 18;
/** Pill gate half-extents when fully open (Gate, `offset` up to 24). */
const GATE_HALF_LONG = 34;
const GATE_HALF_SHORT = 4.5;

export function union(boxes: readonly Box[]): Box {
  return {
    x0: Math.min(...boxes.map((b) => b.x0)),
    y0: Math.min(...boxes.map((b) => b.y0)),
    x1: Math.max(...boxes.map((b) => b.x1)),
    y1: Math.max(...boxes.map((b) => b.y1)),
  };
}

export const overlaps = (a: Box, b: Box) =>
  a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;

export const pad = (b: Box, px: number, top = px): Box => ({
  x0: b.x0 - px,
  y0: b.y0 - top,
  x1: b.x1 + px,
  y1: b.y1 + px,
});

const shift = (b: Box, x: number, y: number): Box => ({
  x0: b.x0 + x,
  y0: b.y0 + y,
  x1: b.x1 + x,
  y1: b.y1 + y,
});

/** Part space → diagram space, relative to the cell's top-left. */
const scaled = (b: Box, s: number): Box => ({
  x0: b.x0 * s,
  y0: b.y0 * s,
  x1: b.x1 * s,
  y1: b.y1 * s,
});

const TAB_TEXT = {
  added: "+ added",
  changed: "~ changed",
  removed: "− removed",
} as const;

type PartGeometry = Pick<
  DiagramPart,
  | "labels"
  | "id"
  | "identity"
  | "scale"
  | "bb"
  | "status"
  | "neutral"
  | "change"
  | "changeNote"
  | "timeline"
  | "ports"
  | "presence"
  | "direction"
>;

const directionOf = (p: { readonly direction?: FlowDirection }) =>
  p.direction ?? "right";

/** A part-space box in the turned part space (unchanged left to right). */
function turnedBox(p: { readonly direction?: FlowDirection }, b: Box): Box {
  const dir = directionOf(p);
  return dir === "right" ? b : applyBox(partTurn(dir), b);
}

/**
 * A box relative to the turned cell's top-left, back in the canonical
 * (left-to-right) cell, where auto-layout works.
 */
export function canonicalLocal(
  p: { readonly direction?: FlowDirection; readonly scale: number },
  b: Box
): Box {
  const dir = directionOf(p);
  return dir === "right" ? b : applyBox(invert(partTurn(dir, p.scale)), b);
}

/** The frame (bounding box), relative to the cell's top-left. */
export function frameLocal(
  p: Pick<DiagramPart, "bb" | "scale" | "direction">
): Box {
  const [x, y, w, h] = p.bb;
  return scaled(turnedBox(p, { x0: x, y0: y, x1: x + w, y1: y + h }), p.scale);
}

/** The frame in the canonical cell (auto-layout's frame of reference). */
export const canonicalFrameLocal = (
  p: Pick<DiagramPart, "bb" | "scale" | "direction">
): Box => canonicalLocal(p, frameLocal(p));

/** Every label the part draws, relative to the cell's top-left. */
export function partLabelsLocal(p: PartGeometry): LabelBox[] {
  const s = p.scale;
  const out: LabelBox[] = [];
  const add = (kind: LabelKind, text: string, b: Box, inPartSpace = true) =>
    out.push({ ...(inPartSpace ? scaled(b, s) : b), kind, owner: p.id, text });
  if (s >= 1) {
    // MachinePart: title, change note and "also" line; status line; tab.
    const at = titleAnchors(directionOf(p), p.bb);
    const title = `${p.identity.name}  ·  ${p.identity.job}`;
    if (!p.labels) add("title", title, textBox(...at.title, title, 22));
    if (p.change === "changed" && p.changeNote)
      add("note", p.changeNote, textBox(...at.note, p.changeNote, 18));
    if (p.identity.aka) {
      const aka = `also  ${p.identity.aka}`;
      add("aka", aka, textBox(...at.aka, aka, 18));
    }
    const status = turnStatus(directionOf(p), p.status);
    const texts = new Set(
      p.neutral ? [] : p.timeline.notes.map(([, text]) => text)
    );
    for (const text of texts)
      add(
        "status",
        text,
        textBox(status.x, status.y, text, 20, status.align ?? "center")
      );
    if (p.change !== "unchanged") {
      const text = TAB_TEXT[p.change];
      const [bx, by] = [p.bb[0], p.bb[1]];
      const frame = turnedBox(p, {
        x0: bx,
        y0: by,
        x1: bx + p.bb[2],
        y1: by + p.bb[3],
      });
      const width = text.length * 10.8 + 20;
      const [tx, ty] = tabAnchor(directionOf(p), p.bb, width) ?? [
        frame.x0 - 8 + 22,
        frame.y0 - 8,
      ];
      add("tab", text, {
        x0: tx,
        y0: ty - 14,
        x1: tx + text.length * 10.8 + 20,
        y1: ty + 14,
      });
    }
  } else if (!p.labels) {
    // FlowDiagram names a part drawn under full scale above its frame.
    const name = p.identity.name;
    const [x, y] = nameLabelLocal(p);
    add("name", name, textBox(x, y, name, NAME_SIZE, "center"), false);
  }
  if (p.labels) {
    for (const l of besideAxis(
      directionOf(p),
      p.scale,
      placedLabels({
        ...p,
        ...turnedLabelGeometry(directionOf(p), p.bb, p.timeline),
        labels: p.labels,
      })
    ))
      if (!l.hover) add("title", l.text, l.box, false);
  }
  return out;
}

/**
 * Centre of the name FlowDiagram draws above a part under full scale,
 * relative to the cell's top-left: above the frame and any gate pill on it.
 */
export function nameLabelLocal(
  p: Pick<DiagramPart, "bb" | "scale" | "timeline" | "direction" | "identity">
): Point {
  const frame = frameLocal(p);
  const top = Math.min(frame.y0, ...gatesLocal(p).map((g) => g.y0));
  if (transposes(directionOf(p))) {
    // Down and up: a rail meets the top of the frame on the axis, so the
    // name starts just past it.
    const [axis] = apply(partTurn(directionOf(p), p.scale), [0, 200 * p.scale]);
    const w = textWidth(p.identity.name, NAME_SIZE);
    return [axis + 12 + w / 2, top - NAME_DY];
  }
  if (directionOf(p) === "right")
    return [(p.bb[0] + p.bb[2] / 2) * p.scale, top - NAME_DY];
  return [(frame.x0 + frame.x1) / 2, top - NAME_DY];
}

/** Gate pills at their widest, relative to the cell's top-left. */
export function gatesLocal(
  p: Pick<DiagramPart, "timeline" | "scale" | "direction">
): Box[] {
  return p.timeline.gates.map((g) =>
    scaled(
      turnedBox(
        p,
        g.orientation === "v"
          ? {
              x0: g.x - GATE_HALF_SHORT,
              y0: g.y - GATE_HALF_LONG,
              x1: g.x + GATE_HALF_SHORT,
              y1: g.y + GATE_HALF_LONG,
            }
          : {
              x0: g.x - GATE_HALF_LONG,
              y0: g.y - GATE_HALF_SHORT,
              x1: g.x + GATE_HALF_LONG,
              y1: g.y + GATE_HALF_SHORT,
            }
      ),
      p.scale
    )
  );
}

/**
 * Everything the part draws that its neighbours must stay clear of: the
 * frame with its change mark and focus ring, gates, labels and ports,
 * relative to the cell's top-left.
 */
export function partExtentLocal(p: PartGeometry): Box {
  const ports = Object.values(p.ports).map(({ local }) => {
    const dir = directionOf(p);
    const [x, y] = dir === "right" ? local : apply(partTurn(dir), local);
    return {
      x0: x * p.scale,
      y0: y * p.scale,
      x1: x * p.scale,
      y1: y * p.scale,
    };
  });
  return union([
    pad(frameLocal(p), RING_PAD),
    ...gatesLocal(p),
    ...partLabelsLocal(p),
    ...ports,
  ]);
}

/** The extent in the canonical cell (auto-layout's frame of reference). */
export const canonicalExtentLocal = (p: PartGeometry): Box =>
  canonicalLocal(p, partExtentLocal(p));

const atCell = (p: Pick<DiagramPart, "position">, b: Box) =>
  shift(b, p.position.x, p.position.y);

export const partFrame = (p: DiagramPart) => atCell(p, frameLocal(p));
export const partExtent = (p: DiagramPart) => atCell(p, partExtentLocal(p));
export const partGates = (p: DiagramPart) =>
  gatesLocal(p).map((g) => atCell(p, g));
export const partLabels = (p: DiagramPart): LabelBox[] =>
  partLabelsLocal(p).map((l) => ({ ...l, ...atCell(p, l) }));

/** The text a laid-out rail label draws: change glyph, then the label. */
export function railLabelText(
  r: Pick<DiagramRail, "label" | "change">
): string | undefined {
  const glyph =
    r.change === "added" ? "+" : r.change === "removed" ? "×" : undefined;
  if (glyph && r.label) return `${glyph} ${r.label}`;
  return glyph ?? r.label;
}

/** Midpoint Wire uses when a rail has no laid-out label position. */
export function railMid(points: readonly Point[]): Point {
  if (points.length === 2)
    return [
      (points[0][0] + points[1][0]) / 2,
      (points[0][1] + points[1][1]) / 2,
    ];
  return points[Math.floor(points.length / 2)];
}

/** Rail label (and change glyph) boxes in diagram space. */
export function railLabels(r: DiagramRail): LabelBox[] {
  const text = railLabelText(r);
  if (!text) return [];
  if (r.labelAt) {
    const [x, y] = r.labelAt;
    return [
      {
        ...textBox(x, y, text, RAIL_LABEL_SIZE, "center"),
        kind: "rail",
        owner: r.id,
        text,
      },
    ];
  }
  // Hand-routed: Wire draws the glyph above and the label under the midpoint.
  const out: LabelBox[] = [];
  const [mx, my] = railMid(r.points);
  if (r.change !== "unchanged")
    out.push({
      ...textBox(mx, my - 20, "+", 22, "center"),
      kind: "mark",
      owner: r.id,
      text: r.change === "added" ? "+" : "×",
    });
  if (r.label)
    out.push({
      ...textBox(mx, my + RAIL_LABEL_DY, r.label, RAIL_LABEL_SIZE, "center"),
      kind: "rail",
      owner: r.id,
      text: r.label,
    });
  return out;
}

/**
 * What a region frames in one arrangement: its parts, and the rails that run
 * between them with their labels, so a loop inside a workflow never runs
 * along the frame's edge. A region laid out with the rest of a diagram can
 * send a loop round a lane shared with other parts; framing that lane would
 * swallow them (or reach another rail's label), so such a region frames its
 * parts alone.
 */
export function regionContents(
  d: Pick<DiagramTimeline, "parts" | "rails">,
  members: readonly string[],
  /** Every part in some region; rails between other parts keep the name lane clear of their labels. */
  grouped: ReadonlySet<string> = new Set(members)
): Box[] {
  const inside = new Set(members);
  const own = d.parts.filter((p) => inside.has(p.id)).map(partExtent);
  const span = own.length ? union(own) : undefined;
  return framedBy(
    own,
    [
      ...d.rails
        .filter((r) => inside.has(r.from.part) && inside.has(r.to.part))
        .map((r) => [
          ...r.points.map(([x, y]) => ({ x0: x, y0: y, x1: x, y1: y })),
          ...railLabels(r),
        ]),
      ...(span
        ? d.rails
            .filter((r) => leaves(inside, grouped, r.from.part, r.to.part))
            .map((r) => runWithin(r.points, span.x0, span.x1))
        : []),
    ],
    [
      ...d.parts.filter((p) => !inside.has(p.id)).map(partExtent),
      // Nor rise into the label of a rail between parts in no region (a
      // region's frame never depends on other regions' rails).
      ...d.rails
        .filter((r) => !grouped.has(r.from.part) && !grouped.has(r.to.part))
        .flatMap(railLabels),
    ]
  );
}

/**
 * A rail between a region and a part in no region (a station, stub or
 * endpoint). Rails to another region stay out of both frames, so framing
 * never pushes one region into its neighbour.
 */
export function leaves(
  inside: ReadonlySet<string>,
  grouped: ReadonlySet<string>,
  from: string,
  to: string
): boolean {
  return inside.has(from)
    ? !inside.has(to) && !grouped.has(to)
    : inside.has(to) && !grouped.has(from);
}

/**
 * The stretch of a rail that runs within `[x0, x1]`: a rail leaving a region
 * keeps that stretch inside the frame, so its lane under the parts sits in
 * the tone instead of along the frame's edge.
 */
export function runWithin(
  points: readonly Point[],
  x0: number,
  x1: number
): Box[] {
  const runs: Box[] = [];
  for (let i = 1; i < points.length; i++) {
    const [ax, ay] = points[i - 1]!;
    const [bx, by] = points[i]!;
    const lo = Math.max(Math.min(ax, bx), x0);
    const hi = Math.min(Math.max(ax, bx), x1);
    if (lo > hi) continue;
    runs.push({ x0: lo, y0: Math.min(ay, by), x1: hi, y1: Math.max(ay, by) });
  }
  return runs;
}

/**
 * A region's own parts plus each inner rail (its points and label, as one
 * group) whose framing keeps the region clear of the `others`. Rails are
 * taken one at a time, so one rail that would cover an outside part leaves
 * the rest framed instead of running along the frame's edge.
 */
export function framedBy(
  own: readonly Box[],
  inner: readonly (readonly Box[])[],
  others: readonly Box[]
): Box[] {
  if (!own.length) return [];
  const kept = [...own];
  for (const rail of inner) {
    if (!rail.length) continue;
    const grown = regionBox([...kept, ...rail]);
    if (!others.some((o) => overlaps(grown, o))) kept.push(...rail);
  }
  return kept;
}

/** A region's reserved box around its contents: padded, name lane on top. */
export const regionBox = (contents: readonly Box[]): Box =>
  pad(union(contents), REGION_PAD, REGION_HEAD);

/** The filled frame a region draws: its reserved box below the name lane. */
export function regionFrame(g: DiagramRegion): Box {
  return {
    x0: g.x,
    y0: g.y + REGION_NAME,
    x1: g.x + g.width,
    y1: g.y + g.height,
  };
}

/** Where a region names itself: in the lane above its frame's top-left corner. */
export function regionLabelAt(g: DiagramRegion): Point {
  return [
    g.x + REGION_LABEL_INSET,
    g.y + (g.liveHeader ? 14 : REGION_NAME / 2),
  ];
}

/** Count line reserved structurally, independent of live count magnitudes. */
export function regionCountAt(g: DiagramRegion): Point {
  return [g.x + REGION_LABEL_INSET, g.y + 38];
}

export function regionLabels(g: DiagramRegion): LabelBox[] {
  const [x, y] = regionLabelAt(g);
  const labels: LabelBox[] = g.label
    ? [
        {
          ...textBox(x, y, g.label, REGION_LABEL_SIZE),
          kind: "region",
          owner: g.id,
          text: g.label,
        },
      ]
    : [];
  if (g.liveHeader) {
    const [cx, cy] = regionCountAt(g);
    labels.push({
      x0: cx,
      x1: g.x + g.width - REGION_LABEL_INSET,
      y0: cy - (REGION_COUNT_SIZE * LINE_EM) / 2,
      y1: cy + (REGION_COUNT_SIZE * LINE_EM) / 2,
      kind: "region",
      owner: g.id,
      text: "reserved live counts",
    });
  }
  return labels;
}

/**
 * Every label the band draws, in diagram space: the heading, each row's
 * name and note, each chip's pill, and the meter's label, rings, count and
 * footnote. Each has its own owner, so no two may overlap.
 */
export function bandLabels(b: DiagramBand): LabelBox[] {
  const out: LabelBox[] = [];
  const add = (kind: LabelKind, owner: string, text: string, box: Box) =>
    out.push({ ...box, kind, owner: `band:${owner}`, text });
  if (b.heading) {
    const h = BAND_HEADING_SIZE * LINE_EM;
    add("band", "heading", b.heading, {
      x0: b.x0,
      y0: b.headingY - h / 2,
      x1: b.x0 + headingWidth(b.heading),
      y1: b.headingY + h / 2,
    });
  }
  b.rows.forEach((r, i) => {
    const line = rowLine(r.name, r.note);
    add("band", `row${i}`, line, textBox(b.x0, r.y, line, BAND_NAME_SIZE));
    r.chips.forEach((c, k) =>
      add("chip", `row${i}.chip${k}`, c.text, {
        x0: c.x,
        y0: r.y - BAND_CHIP_HEIGHT / 2,
        x1: c.x + c.width,
        y1: r.y + BAND_CHIP_HEIGHT / 2,
      })
    );
  });
  const m = b.meter;
  if (m) {
    const n = m.times.length;
    add(
      "meter",
      "meter",
      m.label,
      textBox(m.x, m.labelY, m.label, BAND_NAME_SIZE)
    );
    if (n > 0)
      add("meter", "meter.rings", `${n} rings`, {
        x0: ringX(m, 0) - BAND_METER_RING,
        y0: m.ringsY - BAND_METER_RING,
        x1: ringX(m, n - 1) + BAND_METER_RING,
        y1: m.ringsY + BAND_METER_RING,
      });
    const count = meterCountText(n, n);
    add(
      "meter",
      "meter.count",
      count,
      textBox(meterCountX(m, n), m.ringsY, count, BAND_NAME_SIZE)
    );
    if (m.footnote)
      add(
        "meter",
        "meter.footnote",
        m.footnote,
        textBox(m.x, m.footnoteY, m.footnote, BAND_FOOTNOTE_SIZE)
      );
  }
  return out;
}

/**
 * Every label in a picture that collides with a part's frame, a gate or
 * another owner's label, as readable descriptions (empty when clear). A
 * part's change tab hangs on its own frame by design, so that pair is
 * allowed.
 */
export function labelCollisions(
  d: Pick<DiagramTimeline, "parts" | "rails" | "regions" | "band">
): string[] {
  const drawn = d.parts.filter((p) => p.presence !== "absent");
  const labels: LabelBox[] = [
    ...drawn.flatMap(partLabels),
    ...d.rails.filter((r) => r.presence !== "absent").flatMap(railLabels),
    ...d.regions.flatMap(regionLabels),
    ...(d.band ? bandLabels(d.band) : []),
  ];
  const solids: { owner: string; what: string; box: Box }[] = [
    ...drawn.map((p) => ({
      owner: p.id,
      what: `frame ${p.id}`,
      box: partFrame(p),
    })),
    ...drawn.flatMap((p) =>
      partGates(p).map((box, i) => ({
        owner: p.id,
        what: `gate ${p.id}#${i}`,
        box,
      }))
    ),
  ];
  const name = (l: LabelBox) => `${l.kind} ${l.owner} "${l.text}"`;
  const out: string[] = [];
  labels.forEach((l, i) => {
    for (const s of solids) {
      if (l.kind === "tab" && s.owner === l.owner && s.what.startsWith("frame"))
        continue;
      if (overlaps(l, s.box)) out.push(`${name(l)} × ${s.what}`);
    }
    for (const m of labels.slice(i + 1))
      if (m.owner !== l.owner && overlaps(l, m))
        out.push(`${name(l)} × ${name(m)}`);
  });
  return out;
}
