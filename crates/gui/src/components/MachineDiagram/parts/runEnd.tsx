/* eslint-disable react-refresh/only-export-components -- a part definition with its private mechanism component */
/**
 * run end · stop pauses, finish completes (catalogue "run end"): a clasp in
 * a chamfered stop box whose jaws close as the stop bar drops, and a landing
 * pad at the finish terminal that fills green when the run lands.
 */
import { Burst, Ring } from "../fixtures";
import { FrameClip, PartFrame } from "./frames";
import { Circle, Dot, Plate, Post, popK } from "./kit";
import { RAIL_Y as Y } from "../MachinePart";
import { clamp, track } from "../motion";
import { Rail } from "../Rail";
import { SvgText } from "../SvgText";
import { card, gateV, note, seal, story } from "../timeline";
import type { MachinePartDef, PartScenario } from "./types";

export interface RunEndExtra {
  readonly form?: "combined" | "stop" | "finish";
  /** Stop bar position `[at, 0..1]`: springs to each entry. */
  readonly bar: readonly (readonly [number, number])[];
  /** When the finish terminal fills. */
  readonly done: number | null;
  /** The stopping ring around the run, `[from, to]`, centred on x `ringX` (default 160). */
  readonly ring: readonly [number, number] | null;
  readonly ringX?: number;
  /** The dashed stop-taskrun lane from above, `[x, y0, y1]`. */
  readonly lane: readonly [number, number, number] | null;
}

function runEndStory(
  kind: "finish · task done" | "stopped by user" | "stop step · next run"
): PartScenario<RunEndExtra> {
  const f = kind === "stopped by user";
  const s = story(kind === "stop step · next run" ? 5.2 : 4.6);
  s.gates.push(gateV(270, Y), gateV(390, Y));
  if (kind === "stop step · next run") {
    s.cards.push(
      card(
        28,
        "ink",
        [
          [
            [
              [24, Y],
              [300, Y],
            ],
            0.6,
            0.6,
          ],
        ],
        0.6,
        2.4,
        { col: [[1.5, "edge"]], tags: [["run 1", 0.65, 1.0]] }
      )
    );
    s.cards.push(
      card(
        28,
        "ink",
        [
          [
            [
              [300, Y],
              [500, Y],
            ],
            2.9,
            0.6,
          ],
        ],
        2.85,
        3.9,
        { tags: [["run 2", 2.95, 3.6]] }
      )
    );
    note(s, 0.6, "run 1 at stop step", "ink");
    note(s, 1.5, "run 1 stopped · task open", "dim");
    note(s, 2.7, "next TaskRun starts", "ink");
    note(s, 3.2, "continues from the stop", "dim");
    return {
      name: kind,
      still: 1.8,
      timeline: seal(s),
      extra: {
        bar: [
          [0, 0],
          [0.9, 1],
          [2.7, 0],
        ],
        done: null,
        ring: null,
        lane: null,
      },
    };
  }
  if (f) {
    s.cards.push(
      card(
        28,
        "ink",
        [
          [
            [
              [24, Y],
              [160, Y],
            ],
            0.6,
            0.6,
          ],
        ],
        0.6,
        3.6,
        { col: [[2.1, "edge"]], tags: [["run 1", 0.65, 1.0]] }
      )
    );
    s.cards.push(
      card(
        28,
        "ink",
        [
          [
            [
              [160, 96],
              [160, 170],
            ],
            0.9,
            0.4,
          ],
        ],
        0.9,
        1.4,
        { hollow: true, tags: [["stop", 0.95, 1.35]] }
      )
    );
    note(s, 0.6, "run working", "ink");
    note(s, 1.2, "stop-taskrun · stopping", "amber");
    note(s, 2.1, "stopped · task not done", "dim");
    return {
      name: kind,
      still: 1.6,
      timeline: seal(s),
      extra: {
        bar: [[0, 0]],
        done: null,
        ring: [1.2, 2.1],
        lane: [160, 96, 170],
      },
    };
  }
  s.cards.push(
    card(
      28,
      "ink",
      [
        [
          [
            [24, Y],
            [546, Y],
          ],
          0.6,
          0.9,
        ],
      ],
      0.6,
      1.6,
      { tags: [["run 1", 0.65, 1.0]] }
    )
  );
  note(s, 0.6, "run working", "ink");
  note(s, 1.5, "finish · task completed", "green");
  return {
    name: kind,
    still: 1.7,
    timeline: seal(s),
    extra: { bar: [[0, 0]], done: 1.5, ring: null, lane: null },
  };
}

type Props = { t: number } & RunEndExtra;

/** The bar position 0..1 at `t`. */
const barK = (bar: RunEndExtra["bar"], t: number) => track(bar, t, clamp);

/** Stop: a clasp in the chamfered stop box; its jaws close as the bar drops. */
function Clasp({ bar, t }: Props) {
  const k = barK(bar, t);
  return (
    <FrameClip entity="run end/stop" bb={[270, 140, 120, 120]}>
      <PartFrame entity="run end/stop" x={270} y={140} w={120} h={120} r={12} />
      <Plate x={296} y={150 + 30 * k} w={68} h={8} />
      <Plate x={296} y={242 - 30 * k} w={68} h={8} />
      <Post x={330} y0={146} y1={150} role="edge" />
      <Post x={330} y0={250} y1={254} role="edge" />
    </FrameClip>
  );
}

/** Finish: a landing pad at the terminal (`tx`); it fills green on landing. */
function LandingPad({ t, done }: Props, tx: number) {
  const landed = done != null && t >= done;
  const k = landed ? Math.min(1, popK(t, done)) : 0;
  return (
    <>
      <Circle cx={tx} cy={Y} r={22} />
      <Circle cx={tx} cy={Y} r={16} />
      <Circle cx={tx} cy={Y} r={10} />
      {k > 0 && <Dot cx={tx} cy={Y} r={7 * k} role="green" />}
      {done != null && (
        <Burst
          x={tx}
          y={Y}
          t={t}
          at={done + 0.1}
          role="green"
          r0={14}
          r1={64}
        />
      )}
    </>
  );
}

const RAIL_END = { combined: 546, stop: 390, finish: 270 } as const;

export const runEndMachine: MachinePartDef<RunEndExtra> = {
  part: {
    name: "run end",
    job: "stop pauses, finish completes",
    aka: "stop · finish · stop-taskrun",
  },
  family: "vertebrae workflows",
  footprint: "S",
  bb: [270, 140, 120, 120],
  status: { x: 330, y: 318 },
  scenarios: [
    runEndStory("finish · task done"),
    runEndStory("stopped by user"),
    runEndStory("stop step · next run"),
  ],
  draw: (t, { bar, done, ring, ringX = 160, lane, form = "combined" }) => {
    const p: Props = { t, bar, done, ring, ringX, lane, form };
    const tx = form === "finish" ? 284 : 560;
    const body = (
      <>
        <Rail
          points={[
            [24, Y],
            [RAIL_END[form], Y],
          ]}
        />
        {lane && (
          <Rail
            points={[
              [lane[0], lane[1]],
              [lane[0], lane[2]],
            ]}
            dashed
            dash="4 6"
          />
        )}
        {form !== "finish" && (
          <>
            <Clasp {...p} />
            <SvgText
              x={330}
              y={282}
              runs={[["stop", 400, "dim"]]}
              size={18}
              align="center"
            />
          </>
        )}
        {form !== "stop" && (
          <>
            {LandingPad(p, tx)}
            <SvgText
              x={tx}
              y={236}
              runs={[["finish", 400, "dim"]]}
              size={18}
              align="center"
            />
          </>
        )}
        {ring && (
          <Ring
            x={ringX}
            y={Y}
            t={t}
            from={ring[0]}
            to={ring[1]}
            result="edge"
            r={22}
          />
        )}
      </>
    );
    return form === "combined" ? (
      body
    ) : (
      <g aria-label={form === "stop" ? "Stop step" : "Finish step"}>{body}</g>
    );
  },
};
