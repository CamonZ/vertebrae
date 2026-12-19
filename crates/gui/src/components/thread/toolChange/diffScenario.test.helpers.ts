import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";
import { filePatch } from "./diffPatchBuilder.test.helpers";
import type { FilePatch, RowLocation, SelectionPoint } from "./diffLineMapper";

export interface ScenarioLine {
  id: number;
  text: string;
}

export interface ScenarioCall {
  patch: string;
  before: ScenarioLine[];
  after: ScenarioLine[];
  oldPath: string;
  path: string;
}

export interface Scenario {
  baseline: ScenarioLine[];
  baselinePath: string;
  calls: ScenarioCall[];
  final: ScenarioLine[];
  finalPath: string;
  worktreePatch: string;
}

export interface DrawnPoint {
  point: SelectionPoint;
  location: RowLocation;
}

const REPEATED_POOL = ["", "}", "{", "return;", "x"];

export function drawScenario(tc: TestCase, unique: boolean): Scenario {
  let nextId = 0;
  const fresh = (): ScenarioLine => {
    const id = nextId++;
    return { id, text: unique ? `line ${String(id)}` : tc.draw(gs.sampledFrom(REPEATED_POOL)) };
  };
  const baseline = Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 25 })) }, fresh);
  let renames = 0;
  const baselinePath = "f0.txt";
  let path = baselinePath;
  let state = baseline;
  const calls: ScenarioCall[] = [];
  const callCount = tc.draw(gs.integers({ minValue: 1, maxValue: 5 }));
  for (let c = 0; c < callCount; c++) {
    const before = state;
    const next = [...state];
    const ops = tc.draw(gs.integers({ minValue: 0, maxValue: 4 }));
    for (let o = 0; o < ops; o++) {
      if (tc.draw(gs.booleans()) || next.length === 0) {
        const at = tc.draw(gs.integers({ minValue: 0, maxValue: next.length }));
        next.splice(at, 0, ...Array.from({ length: tc.draw(gs.integers({ minValue: 1, maxValue: 3 })) }, fresh));
      } else {
        const at = tc.draw(gs.integers({ minValue: 0, maxValue: next.length - 1 }));
        next.splice(at, tc.draw(gs.integers({ minValue: 1, maxValue: 2 })));
      }
    }
    const oldPath = path;
    if (tc.draw(gs.integers({ minValue: 0, maxValue: 4 })) === 0) path = `f${String(++renames)}.txt`;
    calls.push({ patch: filePatch({ oldPath, path, before: before.map((l) => l.text), after: next.map((l) => l.text) }), before, after: next, oldPath, path });
    state = next;
  }
  return {
    baseline, baselinePath, calls, final: state, finalPath: path,
    worktreePatch: filePatch({ oldPath: baselinePath, path, before: baseline.map((l) => l.text), after: state.map((l) => l.text) }),
  };
}

export function drawSelectionPoint(tc: TestCase, file: FilePatch): DrawnPoint | null {
  const locations: RowLocation[] = file.hunks.flatMap((hunk, hunkIndex) =>
    hunk.rows.map((row, rowIndex) => ({ hunk, hunkIndex, rowIndex, row }))
  );
  const location = locations.at(tc.draw(gs.integers({ minValue: 0, maxValue: Math.max(0, locations.length - 1) })));
  if (!location) return null;
  const { row } = location;
  const deletions = row.kind === "del" || (row.kind === "context" && tc.draw(gs.booleans()));
  const line = deletions ? row.oldLine : row.newLine;
  if (line === null) return null;
  return { location, point: { side: deletions ? "deletions" : "additions", line } };
}
