/**
 * Property tests of the composite layout (composite.ts), which places every
 * workflow region as a snake and routes the rails between its rows. Hegel
 * generates factories — workflows of every step type, transitions inside a workflow (forward, back and onto themselves),
 * handoffs between workflows in both directions with long and short labels —
 * through the same Atlas adapter the Graph uses, and every composed picture
 * must keep the single-level layout's promises plus its own:
 *
 * - no label collides with a part, gate or other label; parts never overlap
 *   and stay on the canvas; every rail is drawn, starts and ends on its
 *   ports, runs orthogonally, never turns back on itself and never cuts
 *   through a part other than its own stub;
 * - regions never overlap and each frames exactly its own parts;
 * - a workflow's arrangement does not depend on the others: editing one
 *   leaves every other workflow's steps in the same rows and columns, though
 *   a wider neighbour can push a whole column to the right;
 * - steps read in order: neighbours share a row or sit on either side of a
 *   turn, rows alternate, columns continue at the top to the right,
 *   workflows are further apart than rows, and no column is wider than the
 *   maximum row and its edge rails or much taller than a page;
 * - the cache is transparent: a cached layout equals a fresh one.
 */
import { isDeepStrictEqual } from "node:util";
import { beforeEach, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type {
  JsonValue,
  PipelineSummary,
  PipelineWorkflow,
} from "../../../bindings";
import {
  buildMachineFlow,
  factoryEntries,
} from "../../WorkflowAtlas/adapter/buildMachineFlow";
import {
  step,
  workflow,
} from "../../WorkflowAtlas/adapter/machineFlow.fixture";
import { partCenter } from "../../WorkflowAtlas/adapter/taskRunMotionModel";
import {
  compileFlowOrThrow,
  type DiagramPart,
  type DiagramTimeline,
} from "./compile";
import {
  MAX_PAGE_HEIGHT,
  MAX_ROW_WIDTH,
  layoutFlowComposite,
} from "./composite";
import {
  CROSS_LABEL_SIZE,
  labelCollisions,
  overlaps,
  partExtent,
  partFrame,
  railLabelText,
  regionLabels,
  type Box,
} from "./extent";
import { nth } from "./fields";
import {
  labelBox,
  layoutFrom,
  resetLayoutCache,
  unspiked,
  type FlowLayout,
} from "./layout";
import type { FlowSpec } from "./spec";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

beforeEach(resetLayoutCache);

const STEP_TYPES = [
  "llm_inference",
  "structured_inference",
  "execute",
  "route",
  "human_input",
  "wait_children",
  "stop",
  "finish",
] as const;

const label = gs.oneOf(
  gs.sampledFrom(["ready", "repair", "done", "default"]),
  gs.sampledFrom([
    "intake-planning",
    "review units complete, export the findings",
    "needs attention after repeated failure",
  ])
);

/** One workflow's steps and the transitions between them. */
const steps = (name: string) =>
  gs.composite((tc) => {
    const count = tc.draw(
      gs.oneOf(
        gs.integers({ minValue: 1, maxValue: 7 }),
        gs.integers({ minValue: 1, maxValue: 7 }),
        gs.integers({ minValue: 8, maxValue: 40 })
      )
    );
    const list = Array.from({ length: count }, (_, i) =>
      step(
        `${name}${i}`,
        i === count - 1 ? "finish" : tc.draw(gs.sampledFrom(STEP_TYPES)),
        i
      )
    );
    for (const [i, s] of list.entries()) {
      if (i === count - 1) continue;
      const targets = tc.draw(
        gs.arrays(gs.integers({ minValue: 0, maxValue: count - 1 }), {
          maxSize: 2,
        })
      );
      s.transitions_to = [...new Set([i + 1, ...targets])].map(
        (t) => list[t].id
      );
    }
    return list;
  });

/** A factory: 2–6 workflows and the handoffs between them. */
const factory = gs.composite<PipelineSummary>((tc) => {
  const count = tc.draw(gs.integers({ minValue: 2, maxValue: 6 }));
  const names = Array.from({ length: count }, (_, i) => `w${i}`);
  const workflows: PipelineWorkflow[] = names.map((name) =>
    workflow(name, tc.draw(steps(name)))
  );
  const handoffs = tc.draw(gs.integers({ minValue: 1, maxValue: 10 }));
  for (let h = 0; h < handoffs; h++) {
    const from = tc.draw(gs.integers({ minValue: 0, maxValue: count - 1 }));
    const to = tc.draw(gs.integers({ minValue: 0, maxValue: count - 1 }));
    if (from === to) continue;
    const target = workflows[to].workflow_steps;
    workflows[from].transitions.push({
      id: `h${h}`,
      from_workflow_id: names[from],
      to_workflow_id: names[to],
      target_step_id: tc.draw(gs.booleans())
        ? null
        : target[
            tc.draw(gs.integers({ minValue: 0, maxValue: target.length - 1 }))
          ].id,
      label: tc.draw(label),
    });
  }
  return { workflows };
});

const specOf = (summary: PipelineSummary): FlowSpec =>
  buildMachineFlow(summary).spec;

function routeConfigs(
  tc: hegel.TestCase,
  workflows: readonly PipelineWorkflow[]
): Map<string, JsonValue | null> {
  const transition = (own: PipelineWorkflow) =>
    tc.draw(gs.integers({ minValue: 0, maxValue: 2 })) === 0
      ? {
          type: "inter_workflow",
          workflow_id: tc.draw(gs.sampledFrom([...workflows])).id,
        }
      : {
          type: "intra_workflow",
          step_id: tc.draw(gs.sampledFrom([...own.workflow_steps])).id,
        };

  return new Map(
    workflows.flatMap((wf) =>
      wf.workflow_steps
        .filter((s) => s.step_type === "route")
        .map((route) => {
          const count = tc.draw(gs.integers({ minValue: 1, maxValue: 5 }));
          const rules = Array.from({ length: count }, (_, i) => ({
            id: `rule_${String(i)}`,
            transition: transition(wf),
          }));
          return [
            route.id,
            { rules, default: { transition: transition(wf) } },
          ] as const;
        })
    )
  );
}

/** The same workflows with some of them outside the factory on the canvas. */
const factoryWithStubs = gs.composite<FlowSpec>((tc) => {
  const project = tc.draw(factory);
  const drawn = tc.draw(
    gs.integers({ minValue: 2, maxValue: project.workflows.length })
  );
  const inside = project.workflows.slice(0, drawn);

  return buildMachineFlow(
    { workflows: inside },
    routeConfigs(tc, inside),
    "",
    project,
    factoryEntries(inside, project.workflows)
  ).spec;
});

async function laidOut(spec: FlowSpec, cache = true) {
  const layout = await layoutFlowComposite(compileFlowOrThrow(spec), {
    cache,
  });
  const d = compileFlowOrThrow(spec, {
    layout: layoutFrom(layout),
  }).arrangements.at(0);
  if (!d) throw new Error("the factory has no arrangement");

  return { layout, d };
}

function onCanvas(box: Box, d: DiagramTimeline): boolean {
  return box.x0 >= 0 && box.y0 >= 0 && box.x1 <= d.width && box.y1 <= d.height;
}

/**
 * Handoff labels are drawn larger than other rail labels (CROSS_LABEL_SIZE),
 * which `labelCollisions` does not know: check them at their drawn size
 * against every part, region header, other label and workflow they do not leave.
 */
function handoffLabels(d: DiagramTimeline): void {
  const regionOf = new Map(
    d.regions.flatMap((g) => g.parts.map((id) => [id, g.id] as const))
  );
  const labelled = d.rails.flatMap((r) => {
    const text = railLabelText(r);
    if (!text || !r.labelAt) return [];
    const handoff = regionOf.get(r.from.part) !== regionOf.get(r.to.part);
    return [
      {
        id: r.id,
        handoff,
        source: regionOf.get(r.from.part),
        box: labelBox(r.labelAt, text, handoff ? CROSS_LABEL_SIZE : undefined),
      },
    ];
  });
  const crosses = (a: Box, b: Box) =>
    a.x0 < b.x1 && b.x0 < a.x1 && a.y0 < b.y1 && b.y0 < a.y1;
  for (const [i, l] of labelled.entries()) {
    if (!l.handoff) continue;
    check(onCanvas(l.box, d), `handoff label ${l.id} is outside the canvas`);
    for (const p of d.parts)
      check(
        !crosses(l.box, partExtent(p)),
        `handoff label ${l.id} covers ${p.id}`
      );
    for (const g of d.regions) {
      for (const h of regionLabels(g))
        check(
          !crosses(l.box, h),
          `handoff label ${l.id} covers ${g.id}'s header`
        );

      const frame = { x0: g.x, y0: g.y, x1: g.x + g.width, y1: g.y + g.height };
      check(
        g.id === l.source || !crosses(l.box, frame),
        `handoff label ${l.id} reaches into ${g.id}`
      );
    }
    for (const [k, o] of labelled.entries())
      if (k !== i)
        check(
          !crosses(l.box, o.box),
          `handoff label ${l.id} covers label ${o.id}`
        );
  }
}

function geometry(d: DiagramTimeline): void {
  const hit = labelCollisions(d);
  check(hit.length === 0, hit.join("; "));
  handoffLabels(d);
  const boxes = d.parts.map((p) => [p.id, partExtent(p)] as const);
  boxes.forEach(([a, ba], i) => {
    check(onCanvas(ba, d), `${a} is outside the ${d.width}×${d.height} canvas`);
    for (const [b, bb] of boxes.slice(i + 1))
      check(!overlaps(ba, bb), `parts ${a} and ${b} overlap`);
  });
  for (const r of d.rails) {
    check(r.points.length >= 2, `rail ${r.id} is not drawn`);
    check(
      railLabelText(r) === undefined || r.labelAt != null,
      `rail ${r.id} lost its label "${railLabelText(r)}"`
    );
    const from = d.parts.find((p) => p.id === r.from.part)!.ports[r.from.port];
    const to = d.parts.find((p) => p.id === r.to.part)!.ports[r.to.port];
    const [first, last] = [r.points[0], r.points[r.points.length - 1]];
    check(
      Math.abs(first[0] - from.x) < 0.01 && Math.abs(first[1] - from.y) < 0.01,
      `rail ${r.id} leaves ${first} not its port ${[from.x, from.y]}`
    );
    check(
      Math.abs(last[0] - to.x) < 0.01 && Math.abs(last[1] - to.y) < 0.01,
      `rail ${r.id} arrives at ${last} not its port ${[to.x, to.y]}`
    );
    for (let i = 1; i < r.points.length; i++) {
      const [a, b] = [r.points[i - 1], r.points[i]];
      check(
        Math.abs(a[0] - b[0]) < 0.01 || Math.abs(a[1] - b[1]) < 0.01,
        `rail ${r.id} segment ${i} is diagonal`
      );
      const seg = {
        x0: Math.min(a[0], b[0]),
        y0: Math.min(a[1], b[1]),
        x1: Math.max(a[0], b[0]),
        y1: Math.max(a[1], b[1]),
      };
      for (const p of d.parts) {
        const ownStub =
          (i === 1 && p.id === r.from.part) ||
          (i === r.points.length - 1 && p.id === r.to.part);
        if (ownStub) continue;
        const f = partFrame(p);
        check(
          !(seg.x0 < f.x1 && f.x0 < seg.x1 && seg.y0 < f.y1 && f.y0 < seg.y1),
          `rail ${r.id} cuts through ${p.id}`
        );
      }
    }
    for (let i = 2; i < r.points.length; i++) {
      const [a, b, c] = [r.points[i - 2], r.points[i - 1], r.points[i]];
      const dot = (b[0] - a[0]) * (c[0] - b[0]) + (b[1] - a[1]) * (c[1] - b[1]);
      check(dot > -1, `rail ${r.id} turns back on itself at ${b}`);
    }
  }
  for (const [i, g] of d.regions.entries()) {
    for (const h of d.regions.slice(i + 1))
      check(
        g.x + g.width <= h.x ||
          h.x + h.width <= g.x ||
          g.y + g.height <= h.y ||
          h.y + h.height <= g.y,
        `regions ${g.id} and ${h.id} overlap`
      );
    for (const p of d.parts) {
      const e = partExtent(p);
      const inside =
        e.x0 >= g.x - 0.01 &&
        e.y0 >= g.y - 0.01 &&
        e.x1 <= g.x + g.width + 0.01 &&
        e.y1 <= g.y + g.height + 0.01;
      check(
        inside === g.parts.includes(p.id),
        `region ${g.id} ${inside ? "frames" : "misses"} part ${p.id}`
      );
    }
  }
}

const EDGE_RAILS = 640;
const GUTTER_ROOM = 1.5;

const spanned = (boxes: readonly Box[]) => ({
  top: Math.min(...boxes.map((b) => b.y0)),
  bottom: Math.max(...boxes.map((b) => b.y1)),
  left: Math.min(...boxes.map((b) => b.x0)),
  right: Math.max(...boxes.map((b) => b.x1)),
});

function rowsRead(d: DiagramTimeline, members: readonly string[]) {
  const rows: DiagramPart[][] = [];

  for (const id of members) {
    const part = d.parts.find((p) => p.id === id);
    if (!part) throw new Error(`${id} is not drawn`);

    const row = rows.at(-1);
    const first = row?.at(0);
    const besideFirst =
      first !== undefined &&
      first.direction === part.direction &&
      partExtent(part).y1 > partExtent(first).y0;

    if (row && besideFirst) row.push(part);
    else rows.push([part]);
  }

  return rows.map((parts) => ({
    parts,
    leftward: nth(parts, 0).direction === "left",
    ...spanned(parts.map(partExtent)),
  }));
}

type ReadRow = ReturnType<typeof rowsRead>[number];

function columnsRead(rows: readonly ReadRow[]): ReadRow[][] {
  const columns: ReadRow[][] = [];

  for (const row of rows) {
    const column = columns.at(-1);
    const above = column?.at(-1);
    if (column && above && row.top > above.bottom) column.push(row);
    else columns.push([row]);
  }

  return columns;
}

function columnReadsAsSnake(rows: readonly ReadRow[]): void {
  const block = spanned(rows.flatMap((r) => r.parts.map(partExtent)));

  rows.forEach((row, r) => {
    check(row.leftward === (r % 2 === 1), "rows do not alternate");

    row.parts.slice(1).forEach((part, i) => {
      const [before, after] = [partExtent(nth(row.parts, i)), partExtent(part)];
      const ahead = row.leftward ? after.x1 < before.x0 : after.x0 > before.x1;
      check(ahead, `${part.id} does not follow ${nth(row.parts, i).id}`);
    });

    if (r === 0) return;
    const start = partExtent(nth(row.parts, 0));
    const atEdge = row.leftward
      ? block.right - start.x1
      : start.x0 - block.left;
    check(atEdge < 200, `${nth(row.parts, 0).id} starts away from the turn`);
  });
}

function readsAsSnake(d: DiagramTimeline): void {
  const widestPart = Math.max(
    ...d.parts.map((p) => partExtent(p).x1 - partExtent(p).x0)
  );
  const widestColumn = Math.max(MAX_ROW_WIDTH, widestPart) + EDGE_RAILS;
  const rowGaps: number[] = [];

  for (const g of d.regions) {
    const columns = columnsRead(rowsRead(d, g.parts));
    check(
      g.width <= columns.length * widestColumn,
      `${g.id} is wider than its columns`
    );

    columns.forEach((rows, c) => {
      columnReadsAsSnake(rows);
      rowGaps.push(...rows.slice(1).map((r, i) => r.top - nth(rows, i).bottom));
      if (c === 0) return;

      const before = nth(columns, c - 1);
      const right = Math.max(...before.map((row) => row.right));
      check(
        Math.min(...rows.map((row) => row.left)) > right,
        "a column is not to the right of the one before"
      );
      check(before.length % 2 === 1, "a column ends away from the next one");
    });
  }

  for (const above of d.regions)
    for (const below of d.regions) {
      const stacked =
        below.y > above.y &&
        below.x < above.x + above.width &&
        above.x < below.x + below.width;
      if (!stacked) continue;

      const partsOf = (ids: readonly string[]) =>
        spanned(d.parts.filter((p) => ids.includes(p.id)).map(partExtent));
      const gap = partsOf(below.parts).top - partsOf(above.parts).bottom;
      check(
        gap > Math.max(0, ...rowGaps),
        `${below.id} is no further from ${above.id} than a row`
      );
    }

  check(
    d.height <= MAX_PAGE_HEIGHT * GUTTER_ROOM,
    `${String(d.height)} is much taller than a page`
  );
}

function centresOnFrame(d: DiagramTimeline): void {
  for (const part of d.parts) {
    const frame = partFrame(part);
    const [x, y] = partCenter(part);
    check(
      Math.abs(x - (frame.x0 + frame.x1) / 2) < 1e-6 &&
        Math.abs(y - (frame.y0 + frame.y1) / 2) < 1e-6,
      `${part.id} is centred away from its frame`
    );
  }
}

function facesPrevious(d: DiagramTimeline): void {
  for (const g of d.regions)
    for (const id of g.parts) {
      const part = d.parts.find((p) => p.id === id);
      const entry = part?.ports["in"];
      if (!part || !entry) continue;

      const frame = partFrame(part);
      const near = Math.abs(entry.x - frame.x0) < Math.abs(entry.x - frame.x1);
      check(
        near === (part.direction !== "left"),
        `${id} turns its input away from the step before it`
      );
    }
}

/** A workflow's parts and inner rails relative to its region's corner. */
function picture(d: DiagramTimeline, region: string) {
  const g = d.regions.find((r) => r.id === region)!;
  const own = new Set(g.parts);
  const rel = ([x, y]: readonly number[]) => [x - g.x, y - g.y] as const;
  return [
    ...d.parts
      .filter((p) => own.has(p.id))
      .map((p) => ({ id: p.id, points: [rel([p.position.x, p.position.y])] })),
    ...d.rails
      .filter((r) => own.has(r.from.part) && own.has(r.to.part))
      .map((r) => ({ id: r.id, points: r.points.map(rel) })),
  ];
}

function samePicture(
  before: DiagramTimeline,
  after: DiagramTimeline,
  region: string
): boolean {
  const original = picture(before, region);
  const edited = picture(after, region);
  // Translating the whole region can perturb the low bits of a coordinate.
  // Decimal rounding splits equal geometry on either side of a rounding tie.
  const tolerance = 1e-8;
  return (
    original.length === edited.length &&
    original.every(({ id, points }, i) => {
      const next = edited[i];
      return (
        id === next.id &&
        points.length === next.points.length &&
        points.every(
          ([x, y], j) =>
            Math.abs(x - next.points[j][0]) <= tolerance &&
            Math.abs(y - next.points[j][1]) <= tolerance
        )
      );
    })
  );
}

/** Each column's rows, with every step placed from the column's left edge. */
function seatsRead(d: DiagramTimeline, region: string) {
  const members = d.regions.find((r) => r.id === region)?.parts ?? [];

  return columnsRead(rowsRead(d, members)).map((rows) => {
    const edge = Math.min(...rows.map((row) => row.left));

    return rows.map(({ leftward, parts }) => ({
      leftward,
      steps: parts.map((p) => ({
        id: p.id,
        x: Number((partExtent(p).x0 - edge).toFixed(3)),
      })),
    }));
  });
}

const sameSeats = (
  before: DiagramTimeline,
  after: DiagramTimeline,
  region: string
): boolean =>
  isDeepStrictEqual(seatsRead(before, region), seatsRead(after, region));

/** Add a step before the edited workflow's finish. */
function withAddedStep(
  summary: PipelineSummary,
  edited: number
): PipelineSummary {
  const wf = nth(summary.workflows, edited);
  const added = step(`${wf.id}x`, "execute", wf.workflow_steps.length);
  return {
    workflows: summary.workflows.map((w, i) =>
      i === edited
        ? {
            ...w,
            workflow_steps: [
              ...w.workflow_steps.map((s, k) =>
                k === w.workflow_steps.length - 2
                  ? { ...s, transitions_to: [...s.transitions_to, added.id] }
                  : s
              ),
              { ...added, workflow_id: w.id },
            ],
          }
        : w
    ),
  };
}

test("a sibling translation preserves an inner rail at a rounding tie", async () => {
  // The saved Hegel example placed a w1 bend at relative y ≈ 360.575.
  const targets = [[1, 3], [2, 4], [3, 1], [4], [5, 0], [6, 0], []];
  const middle = workflow(
    "w1",
    targets.map((destinations, i) => ({
      ...step(`w1${i}`, i === 1 || i === 6 ? "finish" : "llm_inference", i),
      transitions_to: destinations.map((target) => `w1${target}`),
    }))
  );
  const summary = {
    workflows: [
      workflow("w0", [step("w00", "finish", 0)]),
      middle,
      workflow("w2", [step("w20", "finish", 0)]),
    ],
  };
  const before = await laidOut(specOf(summary), false);
  const after = await laidOut(specOf(withAddedStep(summary, 0)), false);
  const region = before.d.regions.find((g) => g.label === "w1")!;
  check(samePicture(before.d, after.d, region.id), "w1 changed inside");
});

test.each([
  { count: 2, handoffs: [[0, 1]] },
  {
    count: 6,
    handoffs: [
      [0, 2],
      [4, 0],
    ],
  },
] as const)(
  "long handoffs fit among $count workflows",
  async ({ count, handoffs }) => {
    const workflows = Array.from({ length: count }, (_, index) => {
      const name = `w${String(index)}`;
      if (count === 2 || (index !== 1 && index !== 3))
        return workflow(name, [step(`${name}0`, "finish", 0)]);

      const start = step(`${name}0`, "llm_inference", 0);
      const middle = step(`${name}1`, "finish", 1);
      start.transitions_to = [middle.id];
      middle.transitions_to = [`${name}2`];
      return workflow(name, [start, middle, step(`${name}2`, "finish", 2)]);
    });

    for (const [index, [from, to]] of handoffs.entries()) {
      const source = workflows.at(from);
      const target = workflows.at(to);
      if (!source || !target) throw new Error("Missing handoff workflow");

      source.transitions.push({
        id: `h${String(index)}`,
        from_workflow_id: source.id,
        to_workflow_id: target.id,
        target_step_id: null,
        label: "review units complete, export the findings",
      });
    }

    const { d } = await laidOut(specOf({ workflows }), false);
    geometry(d);
  }
);

test("a long handoff label still finds room beside two short ones", async () => {
  const handoff = (
    id: string,
    from: string,
    to: string,
    label: string,
    target: string | null = null
  ) => ({
    id,
    from_workflow_id: from,
    to_workflow_id: to,
    target_step_id: target,
    label,
  });
  const start = step("w00", "llm_inference", 0);
  start.transitions_to = ["w01"];
  const summary: PipelineSummary = {
    workflows: [
      {
        ...workflow("w0", [start, step("w01", "finish", 1)]),
        transitions: [handoff("h0", "w0", "w1", "ready")],
      },
      {
        ...workflow("w1", [step("w10", "finish", 0)]),
        transitions: [
          handoff("h1", "w1", "w0", "ready"),
          handoff(
            "h2",
            "w1",
            "w0",
            "review units complete, export the findings",
            "w01"
          ),
        ],
      },
    ],
  };

  const { d } = await laidOut(specOf(summary), false);
  geometry(d);
});

test(
  "composed factories keep every layout promise",
  () =>
    hegel.testAsync(
      async (tc) => {
        resetLayoutCache();
        const { d } = await laidOut(specOf(tc.draw(factory)));
        geometry(d);
        readsAsSnake(d);
        facesPrevious(d);
        centresOnFrame(d);
      },
      { testCases: 100 }
    ),
  240_000
);

test("entry markers and dense handoffs leave room for gaps between workflows", async () => {
  const infer = "llm_inference";
  const chains = [
    ["route", "route", infer, "finish"],
    ["finish"],
    [infer, infer, infer, infer, "finish"],
    [infer, infer, infer, "route", infer, infer, "finish"],
    ["finish"],
  ];
  const workflows = chains.map((chain, index) => {
    const id = `w${String(index)}`;
    const steps = chain.map((type, order) => {
      const item = step(id + String(order), type, order);
      if (order + 1 < chain.length) item.transitions_to = [id + String(order + 1)];
      return item;
    });
    return workflow(id, steps);
  });
  const handoff = (id: string, from: string, to: string, target: string | null = null) => ({
    id, from_workflow_id: from, to_workflow_id: to, target_step_id: target, label: "ready",
  });
  nth(workflows, 0).transitions.push(handoff("h0", "w0", "w1"), handoff("h2", "w0", "w2"));
  nth(workflows, 1).transitions.push(handoff("h3", "w1", "w0", "w01"));

  const decision = (workflow_id: string) => ({ transition: { type: "inter_workflow", workflow_id } });
  const route = (...targets: string[]) => ({
    rules: targets.map((target, i) => ({ id: `rule_${String(i)}`, ...decision(target) })),
    default: decision("w1"),
  });
  const configs = new Map([
    ["w00", route("w0", "w0", "w1", "w1", "w1")],
    ["w01", route("w1")],
    ["w33", route("w0", "w0", "w0")],
  ]);
  const inside = workflows.slice(0, 4);
  const { spec } = buildMachineFlow(
    { workflows: inside }, configs, "", { workflows }, factoryEntries(inside, workflows)
  );
  const { d } = await laidOut(spec);
  geometry(d);
  readsAsSnake(d);
  facesPrevious(d);
  centresOnFrame(d);
});

test(
  "factories with entry markers and outside stubs keep every layout promise",
  () =>
    hegel.testAsync(
      async (tc) => {
        resetLayoutCache();
        const { d } = await laidOut(tc.draw(factoryWithStubs));
        geometry(d);
        readsAsSnake(d);
        facesPrevious(d);
        centresOnFrame(d);
      },
      { testCases: 100 }
    ),
  240_000
);

test(
  "editing one workflow rearranges none of the others",
  () =>
    hegel.testAsync(
      async (tc) => {
        resetLayoutCache();
        const summary = tc.draw(factory);
        const edited = tc.draw(
          gs.integers({ minValue: 0, maxValue: summary.workflows.length - 1 })
        );
        const before = await laidOut(specOf(summary));

        const wf = nth(summary.workflows, edited);
        const next = withAddedStep(summary, edited);
        const after = await laidOut(specOf(next));
        for (const g of before.d.regions) {
          if (g.label === wf.name) continue;
          check(
            sameSeats(before.d, after.d, g.id),
            `workflow ${g.label} was rearranged when ${wf.name} was edited`
          );
        }
        geometry(after.d);
      },
      { testCases: 20 }
    ),
  240_000
);

test("a wider workflow above moves a column without rearranging it", async () => {
  const chain = Array.from({ length: 30 }, (_, i) => ({
    ...step(`w1${String(i)}`, i === 29 ? "finish" : "human_input", i),
    transitions_to: i === 29 ? [] : [`w1${String(i + 1)}`],
  }));
  const summary = {
    workflows: [
      workflow("w0", [step("w00", "finish", 0)]),
      workflow("w1", chain),
    ],
  };

  const before = await laidOut(specOf(summary), false);
  const after = await laidOut(specOf(withAddedStep(summary, 0)), false);
  const long = nth(before.d.regions, 1).id;

  check(seatsRead(before.d, long).length > 1, "w1 does not wrap");
  check(sameSeats(before.d, after.d, long), "w1 was rearranged");
  check(!samePicture(before.d, after.d, long), "w1's second column stayed");
});

test(
  "a cached composite layout equals a fresh one",
  () =>
    hegel.testAsync(
      async (tc) => {
        resetLayoutCache();
        const spec = specOf(tc.draw(factory));
        const fresh: FlowLayout = (await laidOut(spec, false)).layout;
        const flow = compileFlowOrThrow(spec);
        const drafts: FlowLayout[] = [];
        const onDraft = (draft: FlowLayout) => { drafts.push(draft); };
        const first = await layoutFlowComposite(flow, { onDraft });
        const again = await layoutFlowComposite(flow, { onDraft });

        check(drafts.length === 1, "only the cold request should emit a draft");
        const draft = nth(drafts, 0);
        check(isDeepStrictEqual(draft.positions, first.positions), "steps moved");
        check(isDeepStrictEqual(draft.regions, first.regions), "regions moved");
        for (const { id } of nth(flow.arrangements, 0).rails) {
          const points = draft.routes?.[id]?.points;
          check(Boolean(points?.length), "draft omitted a rail");
          check(isDeepStrictEqual(points, first.routes?.[id]?.points), "rail geometry changed");
        }

        check(
          JSON.stringify(first) === JSON.stringify(fresh),
          "the cached layout differs from a fresh one"
        );
        check(
          JSON.stringify(again) === JSON.stringify(fresh),
          "a cache hit differs from a fresh layout"
        );
      },
      { testCases: 15 }
    ),
  240_000
);

test("removing spikes keeps the ends, never turns back, and changes nothing else", () =>
  hegel.test(
    (tc) => {
      // An orthogonal walk with arbitrary reversals.
      const moves = tc.draw(
        gs.arrays(
          gs.tuples(gs.booleans(), gs.integers({ minValue: -5, maxValue: 5 })),
          { minSize: 1, maxSize: 12 }
        )
      );
      const points: [number, number][] = [[0, 0]];
      for (const [vertical, d] of moves) {
        if (d === 0) continue;
        const [x, y] = points[points.length - 1];
        points.push(vertical ? [x, y + d * 10] : [x + d * 10, y]);
      }
      const out = unspiked(points);
      check(
        JSON.stringify(out[0]) === JSON.stringify(points[0]) &&
          JSON.stringify(out[out.length - 1]) ===
            JSON.stringify(points[points.length - 1]),
        "the ends moved"
      );
      for (let i = 2; i < out.length; i++) {
        const [a, b, c] = [out[i - 2], out[i - 1], out[i]];
        const collinear =
          (a[0] === b[0] && b[0] === c[0]) || (a[1] === b[1] && b[1] === c[1]);
        const dot =
          (b[0] - a[0]) * (c[0] - b[0]) + (b[1] - a[1]) * (c[1] - b[1]);
        check(!(collinear && dot < 0), `turns back at ${b}`);
      }
      for (let i = 1; i < out.length; i++)
        check(
          out[i][0] === out[i - 1][0] || out[i][1] === out[i - 1][1],
          "a diagonal appeared"
        );
      check(
        JSON.stringify(unspiked(out)) === JSON.stringify(out),
        "removing spikes twice changes the route again"
      );
      // Every kept point is one of the route's own points.
      const own = new Set(points.map((p) => JSON.stringify(p)));
      check(
        out.every((p) => own.has(JSON.stringify(p))),
        "a new point appeared"
      );
    },
    { testCases: 500 }
  ));

const handoffFactory = (counts: number[], ids: string[]): PipelineSummary => {
  const workflows = counts.map((count, w) => {
    const name = `w${String(w)}`;
    return workflow(
      name,
      Array.from({ length: count }, (_, i) => ({
        ...step(`${name}${String(i)}`, i === count - 1 ? "finish" : "llm_inference", i),
        transitions_to: i === count - 1 ? [] : [`${name}${String(i + 1)}`],
      }))
    );
  });
  for (const id of ids)
    nth(workflows, 0).transitions.push({
      id,
      from_workflow_id: "w0",
      to_workflow_id: "w1",
      target_step_id: null,
      label: "review units complete, export the findings",
    });
  return { workflows };
};

test("a long handoff across the top row stays entirely on the canvas", async () => {
  const summary = handoffFactory([1, 1, 1, 17, 1], ["h0"]);
  const { d } = await laidOut(specOf(summary), false);
  geometry(d);
});

test("parallel handoffs fit beside a short run after editing the source", async () => {
  const summary = handoffFactory([3, 2], ["h0", "h3"]);
  const { d } = await laidOut(specOf(withAddedStep(summary, 0)), false);
  geometry(d);
});
