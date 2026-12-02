/* eslint-disable react-refresh/only-export-components -- a part definition with its private mechanism component */
/**
 * structured step · asks typed questions (catalogue "structured step"): an
 * answer hole with one slider per question in a tab frame, then a schema
 * check frame.
 */
import { Hole, Spinner } from "../fixtures";
import { lampAt, type LampStep } from "../geometry";
import { RAIL_Y as Y } from "../MachinePart";
import type { CardRole } from "../palette";
import { Rail } from "../Rail";
import { card, gateV, note, seal, story } from "../timeline";
import type { MachinePartDef, PartScenario } from "./types";
import type { ReactNode } from "react";
import { Mechanisms, PartFrame } from "./frames";
import { Check, Dot, Line, Plate } from "./kit";

export interface StructuredExtra {
  /** The spinner turns between these times. */
  readonly wait: readonly [number, number];
  /** Schema check flashes `[at, outcome]`. */
  readonly chk: readonly (readonly [number, CardRole])[];
  /** One lamp timeline per question. */
  readonly lamps: readonly (readonly LampStep[])[];
}

function structuredStory(
  kind: "answered" | "answer rejected"
): PartScenario<StructuredExtra> {
  const f = kind === "answer rejected";
  const s = story(4.8);
  s.gates.push(gateV(180, Y), gateV(460, Y));
  const lamps: LampStep[][] = [
    [
      [0, "off"],
      [1.45, "green"],
    ],
    [
      [0, "off"],
      [1.8, "green"],
    ],
    [
      [0, "off"],
      [2.15, f ? "amber" : "green"],
    ],
  ];
  s.cards.push(
    card(
      36,
      "ink",
      [
        [
          [
            [24, Y],
            [270, Y],
          ],
          0.6,
          0.6,
        ],
        [
          [
            [270, Y],
            [402, Y],
          ],
          2.45,
          0.4,
        ],
        ...(f
          ? []
          : [
              [
                [
                  [402, Y],
                  [616, Y],
                ],
                3.05,
                0.6,
              ] as const,
            ]),
      ],
      0.6,
      f ? 4.0 : 3.7,
      {
        col: [
          [2.45, "ink"],
          [2.85, f ? "red" : "green"],
        ],
        tags: [
          ["state + 3 qs", 0.65, 1.05],
          [f ? "q3: maybe" : "answers", 2.95, 3.6, f ? 32 : -22],
        ],
      }
    )
  );
  note(s, 0.6, "state + questions in", "ink");
  note(s, 1.2, "asking · typesafe", "dim");
  note(s, 1.45, "1 of 3 answered", "amber");
  note(s, 2.15, "3 of 3 answered", "ink");
  note(
    s,
    2.85,
    f ? "q3 not in its enum · step failed" : "answers fit · step done",
    f ? "red" : "green"
  );
  return {
    name: kind,
    still: f ? 3.2 : 2.95,
    timeline: seal(s),
    extra: { wait: [1.2, 2.3], chk: [[2.85, f ? "red" : "green"]], lamps },
  };
}

const X0 = 180;
const W = 280;
const H = 180;

/** The W and E leads. */
function Scene({ children }: { children?: ReactNode }) {
  return (
    <>
      <Rail
        points={[
          [24, Y],
          [X0, Y],
        ]}
      />
      <Rail
        points={[
          [X0 + W, Y],
          [616, Y],
        ]}
      />
      <Mechanisms entity="structured step">{children}</Mechanisms>
    </>
  );
}

type Props = { t: number } & StructuredExtra;

/** Fill 0..1 of question `i`'s lamp at `t`. */
const fill = (lamps: StructuredExtra["lamps"], i: number, t: number) =>
  Math.min(1, lampAt(lamps[i] ?? [], t)[1]);
const role = (lamps: StructuredExtra["lamps"], i: number, t: number) =>
  lampAt(lamps[i] ?? [], t)[0];

/* ---------- Sliders: one slider per question ---------- */

function Sliders({ t, lamps, chk, wait }: Props) {
  return (
    <Scene>
      <PartFrame entity="structured step" x={X0} y={110} w={W} h={H} />
      <Hole x={270} y={Y} />
      <Spinner x={270} y={Y} t={t} from={wait[0]} to={wait[1]} />
      {[134, 156, 178].map((y, i) => {
        const x = 222 + 96 * fill(lamps, i, t);
        return (
          <g key={y}>
            <Line x1={214} y1={y} x2={326} y2={y} />
            <Plate x={x - 5} y={y - 7} w={10} h={14} r={2} />
            <Dot cx={x} cy={y} r={2.5} role={role(lamps, i, t) ?? "edge"} />
          </g>
        );
      })}
      <Check x={402} y={Y} t={t} flashes={chk} />
    </Scene>
  );
}

export const structuredStepMachine: MachinePartDef<StructuredExtra> = {
  part: {
    name: "structured step",
    job: "asks typed questions",
    aka: "structured_inference · typesafe · System One",
  },
  family: "vertebrae workflows",
  footprint: "M",
  bb: [180, 110, 280, 180],
  status: { x: 320, y: 322 },
  scenarios: [structuredStory("answered"), structuredStory("answer rejected")],
  draw: (t, e) => <Sliders t={t} {...e} />,
};
