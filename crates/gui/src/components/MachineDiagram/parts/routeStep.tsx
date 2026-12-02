/* eslint-disable react-refresh/only-export-components -- a part definition with its private mechanism component */
import { routeTopology, type RouteTopologyProps } from "../flow/parts/topology";
import { RAIL_Y as Y } from "../MachinePart";
import { clamp, valueAt } from "../motion";
import type { CardRole } from "../palette";
import { Rail } from "../Rail";
import { SvgText } from "../SvgText";
import { card, gateV, note, seal, story } from "../timeline";
import type { MachinePartDef, PartScenario } from "./types";
import type { ReactNode } from "react";
import { Mechanisms, PartFrame } from "./frames";
import { Dot, Line, Pivot, Plate, clampK } from "./kit";
/**
 * route step · picks the next step by rules (catalogue "route step"): rule
 * tiles r1, r2, else lit in order, then a throw bar shifts the turnout's
 * blades to the chosen transition, in a pointed frame.
 */

interface RuleTile {
  readonly x: number;
  readonly label: string;
  /** Colour changes after the edge-coloured start. */
  readonly col: readonly (readonly [number, CardRole])[];
}

export interface RouteExtra {
  readonly topology?: RouteTopologyProps;
  readonly tiles: readonly RuleTile[];
  /** The arm swings to out rail `to` (0 top, 1 middle, 2 bottom) at `at`. */
  readonly arm: readonly [at: number, to: 0 | 1 | 2];
  /** Labels of the three transitions (default review, docs, plan). */
  readonly labels?: readonly string[];
}

const OUT_Y = [150, Y, 250] as const;
const OUT_LABELS = ["review", "docs", "plan"] as const;
const PIVOT = [300, Y] as const;

function routeStory(
  kind: "rule matches" | "no rule, no default" | "default taken"
): PartScenario<RouteExtra> {
  const f = kind === "no rule, no default";
  const dflt = kind === "default taken";
  const s = story(4.4);
  s.gates.push(gateV(200, Y), gateV(400, 150), gateV(400, Y), gateV(400, 250));
  const to: 0 | 1 | 2 = f ? 0 : dflt ? 2 : 1;
  const tiles: RuleTile[] = [
    {
      x: 236,
      label: "r1",
      col: [
        [1.1, "amber"],
        [1.4, "edge"],
      ],
    },
    {
      x: 300,
      label: "r2",
      col: [
        [1.4, "amber"],
        [1.7, f || dflt ? "edge" : "green"],
      ],
    },
    {
      x: 364,
      label: f ? "none" : "else",
      col:
        f || dflt
          ? [
              [1.7, "amber"],
              [2.0, f ? "red" : "green"],
            ]
          : [],
    },
  ];
  if (f)
    s.cards.push(
      card(
        28,
        "ink",
        [
          [[[24, Y], [...PIVOT]], 0.6, 0.55],
          [[[...PIVOT], [24, Y]], 2.4, 0.6],
        ],
        0.6,
        3.1,
        {
          col: [[2.0, "red"]],
          lean: [2.4],
          tags: [
            ["run", 0.65, 1.0],
            ["no transition", 2.55, 3.05],
          ],
        }
      )
    );
  else
    s.cards.push(
      card(
        28,
        "ink",
        [
          [[[24, Y], [...PIVOT]], 0.6, 0.55],
          [[[...PIVOT], [400, OUT_Y[to]], [600, OUT_Y[to]]], 2.1, 0.6],
        ],
        0.6,
        2.8,
        { tags: [["run", 0.65, 1.0]] }
      )
    );
  note(s, 0.6, "evaluating rules", "dim");
  note(s, 1.4, "r1 no", "dim");
  if (f) {
    note(s, 1.7, "r2 no", "dim");
    note(s, 2.0, "no rule · no default · step failed", "red");
  } else if (dflt) {
    note(s, 1.7, "r2 no", "dim");
    note(s, 2.0, "default → plan", "ink");
  } else note(s, 1.7, "r2 yes → docs", "ink");
  return {
    name: kind,
    still: f ? 2.7 : dflt ? 2.2 : 2.0,
    timeline: seal(s),
    extra: { tiles, arm: [1.75, to] },
  };
}

const armAngle = (i: 0 | 1 | 2) => Math.atan2(OUT_Y[i] - Y, 100);

const X0 = 200;
const W = 200;

type Props = { t: number } & RouteExtra;

/** Story leads: in from W, three out rails with their labels. */
function Story({
  labels,
  children,
}: {
  labels: readonly string[];
  children: ReactNode;
}) {
  return (
    <>
      <Rail
        points={[
          [24, Y],
          [X0, Y],
        ]}
      />
      {OUT_Y.map((y) => (
        <Rail
          key={y}
          points={[
            [400, y],
            [600, y],
          ]}
        />
      ))}
      {labels.slice(0, 3).map((label, i) => (
        <SvgText
          key={label}
          x={596}
          y={170 + 50 * i}
          runs={[[label, 400, "dim"]]}
          size={18}
          align="right"
        />
      ))}
      <Mechanisms entity="route step">{children}</Mechanisms>
    </>
  );
}

/** The rule tiles' colour at `t`. */
const tileRole = (q: RouteExtra["tiles"][number], t: number) =>
  valueAt<CardRole>([[-1e9, "edge"], ...q.col], t);

/** The topology frame with the pivot and the rows' glyphs. */
function Topology({
  topology,
  row,
  children,
}: {
  topology: RouteTopologyProps;
  row?: (
    r: { id: string; x: number; y: number; label: string },
    i: number
  ) => ReactNode;
  children?: ReactNode;
}) {
  const { bb, rows } = routeTopology(topology);
  // The decision frame's own anchors: the in port and one out port per row.
  const ports = { w: [Y], e: rows.map((r) => r.y), top: [] };
  return (
    <g aria-label="Route decisions">
      <PartFrame
        entity="route step"
        x={bb[0]}
        y={bb[1]}
        w={bb[2]}
        h={bb[3]}
        ports={ports}
      />
      <Mechanisms entity="route step" bb={bb} ports={ports}>
        <Line x1={200} y1={Y} x2={220} y2={Y} role="plate" w={3} />
        <Dot cx={220} cy={Y} r={8} role="plate" />
        {rows.map((r, i) => (
          <g key={r.id} data-port={r.id}>
            {row?.(r, i)}
            <Line x1={r.x - 32} y1={r.y} x2={r.x} y2={r.y} role="plate" w={3} />
            <SvgText
              x={240}
              y={r.y + 1}
              runs={[[r.label, 400, "dim"]]}
              size={18}
            />
          </g>
        ))}
        {children}
      </Mechanisms>
    </g>
  );
}

/** The pivot hub. */
function Hub() {
  return <Dot cx={PIVOT[0]} cy={PIVOT[1]} r={8} role="plate" />;
}

/* ---------- Turnout: a throw bar shifts the blades ---------- */

function Turnout({ t, tiles, arm, labels = OUT_LABELS, topology }: Props) {
  if (topology) {
    // A yard ladder: one spine through the pivot, a short lead into each
    // row. A blade per decision fanned across the labels and read as noise.
    const ys = [Y, ...routeTopology(topology).rows.map((r) => r.y)];
    return (
      <Topology
        topology={topology}
        row={(r) => (
          <Line x1={220} y1={r.y} x2={232} y2={r.y} role="plate" w={3} />
        )}
      >
        <Line
          x1={220}
          y1={Math.min(...ys)}
          x2={220}
          y2={Math.max(...ys)}
          role="plate"
          w={3}
        />
      </Topology>
    );
  }
  const k = clampK(t, arm[0], arm[0] + 0.3);
  const a = armAngle(arm[1]) * clamp(t - arm[0]);
  const dx = (arm[1] === 0 ? -10 : arm[1] === 2 ? 10 : 0) * k;
  return (
    <Story labels={labels}>
      <PartFrame entity="route step" x={X0} y={110} w={W} h={150} />
      {[222, 240, 258].map((x, i) => (
        <Dot key={x} cx={x} cy={182} r={4} role={tileRole(tiles[i], t)} />
      ))}
      <Plate x={296 + dx} y={172} w={8} h={56} />
      <Pivot px={PIVOT[0]} py={PIVOT[1]} len={70} angle={a} w={5} />
      <Hub />
    </Story>
  );
}

export const routeStepMachine: MachinePartDef<RouteExtra> = {
  part: {
    name: "route step",
    job: "picks the next step by rules",
    aka: "route · route_config · rules + default",
  },
  family: "vertebrae workflows",
  footprint: "S",
  bb: [200, 110, 200, 180],
  status: { x: 300, y: 322 },
  scenarios: [
    routeStory("rule matches"),
    routeStory("no rule, no default"),
    routeStory("default taken"),
  ],
  draw: (t, e) => <Turnout t={t} {...e} />,
};
