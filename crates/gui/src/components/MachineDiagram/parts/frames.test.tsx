/**
 * The workflow parts' frames: each part is drawn in its own shape, every
 * registry port sits on the drawn outline inside the declared box, and the
 * drawings use palette roles only, with no inline motion.
 */
import { render } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { KindLegend } from "../../WorkflowAtlas/KindLegend";
import { createFlowRegistry } from "../flow/defaults";
import { MachineDiagram } from "../MachineDiagram";
import { UNIVERSAL_STATES } from "../universalStates";
import executeSrc from "./executeStep.tsx?raw";
import factorySrc from "./factory.tsx?raw";
import framesSrc from "./frames.tsx?raw";
import humanGateSrc from "./humanGate.tsx?raw";
import {
  CatalogPart,
  machinePartFor,
  type CatalogView,
  type MachinePartDef,
} from "./index";
import inferenceSrc from "./inferenceStep.tsx?raw";
import kitSrc from "./kit.tsx?raw";
import routeSrc from "./routeStep.tsx?raw";
import runEndSrc from "./runEnd.tsx?raw";
import structuredSrc from "./structuredStep.tsx?raw";
import waitChildrenSrc from "./waitChildren.tsx?raw";
import workflowSrc from "./workflow.tsx?raw";
import {
  PART_ANCHORS,
  PART_FRAME,
  frameGeometry,
  type FrameShape,
  type FramedPart,
} from "./frames";

const IDLE: CatalogView = { kind: "state", state: "idle" };
const FRAMED = Object.keys(PART_FRAME) as FramedPart[];

afterEach(() => document.documentElement.classList.remove("light"));

function partHtml(part: string, view: CatalogView = IDLE): string {
  const def = machinePartFor(part) as unknown as MachinePartDef;
  const { container, unmount } = render(
    <MachineDiagram label={def.part.name} labels={false}>
      <CatalogPart def={def} view={view} labels={false} reducedMotion={false} />
    </MachineDiagram>
  );
  const html = container.querySelector(".md-part")!.innerHTML;
  unmount();
  return html;
}

/** Palette roles only (--md-*): no literal colour values. */
function expectPaletteOnly(html: string) {
  expect(
    html.match(/(?:fill|stroke)="(?!var\(--md-|none|url\()[^"]*"/g)
  ).toBeNull();
  expect(html).not.toMatch(/#[0-9a-fA-F]{3,8}\b(?![\w-])/);
}

/** The points of a frame path in order (arcs and curves by their end points). */
function outline(d: string): [number, number][] {
  const tokens = d.match(/[MHVLACSQZ]|-?[\d.]+/g) ?? [];
  const pts: [number, number][] = [];
  let cur: [number, number] = [0, 0];
  let i = 0;
  const num = () => Number(tokens[i++]);
  while (i < tokens.length) {
    const cmd = tokens[i++];
    if (cmd === "M" || cmd === "L") cur = [num(), num()];
    else if (cmd === "H") cur = [num(), cur[1]];
    else if (cmd === "V") cur = [cur[0], num()];
    else if (cmd === "A") {
      i += 5;
      cur = [num(), num()];
    } else if (cmd === "C" || cmd === "S") {
      i += 4;
      cur = [num(), num()];
    } else if (cmd === "Q") {
      i += 2;
      cur = [num(), num()];
    } else continue;
    pts.push(cur);
  }
  return pts;
}

function distanceToSegment(
  p: readonly [number, number],
  a: readonly [number, number],
  b: readonly [number, number]
): number {
  const dx = b[0] - a[0];
  const dy = b[1] - a[1];
  const len2 = dx * dx + dy * dy;
  const t = len2
    ? Math.max(0, Math.min(1, ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / len2))
    : 0;
  return Math.hypot(p[0] - (a[0] + t * dx), p[1] - (a[1] + t * dy));
}

/** The shaped frame a drawing draws (null for the box). */
function drawnFrame(html: string) {
  const box = /<g class="md-box" data-frame="([a-z]+)"/.exec(html);
  const path = /<path[^>]*\sd="([^"]*)"[^>]*data-bb="([^"]*)"/.exec(html);
  if (!box || !path) return null;
  return {
    shape: box[1] as FrameShape,
    d: path[1],
    bb: path[2].split(" ").map(Number) as [number, number, number, number],
  };
}

function outlineDistance(d: string, p: readonly [number, number]) {
  const pts = outline(d);
  return Math.min(
    ...pts.map((a, i) => distanceToSegment(p, a, pts[(i + 1) % pts.length]))
  );
}

const partOf = (entity: FramedPart) => entity.split("/")[0];

describe("the workflow parts' frames", () => {
  it("match the registry's ports", () => {
    for (const [part, anchors] of Object.entries(PART_ANCHORS)) {
      const ports = Object.values(createFlowRegistry().parts.get(part)!.ports);
      const ys = (side: string) =>
        ports.filter((p) => p.side === side).map((p) => p.y);
      expect(anchors.w, part).toEqual(ys("W"));
      expect(anchors.e, part).toEqual(ys("E"));
      expect(anchors.top, part).toEqual(
        ports.filter((p) => p.side === "N").map((p) => p.x)
      );
    }
  });

  it("draw each step in its shape with every port on the outline, inside the declared box", () => {
    for (const entity of FRAMED) {
      const shape = PART_FRAME[entity];
      if (shape === "box" || /^(workflow|factory)$/.test(entity)) continue;
      const part = partOf(entity);
      const def = machinePartFor(part)!;
      const frame = drawnFrame(partHtml(part));
      expect(frame?.shape, entity).toBe(shape);
      for (const [name, port] of Object.entries(
        createFlowRegistry().parts.get(part)!.ports
      ))
        expect(
          outlineDistance(frame!.d, [port.x, port.y]),
          `${entity} port ${name}`
        ).toBeLessThan(0.6);
      const [x, y, w, h] = def.bb;
      for (const [px, py] of outline(frame!.d)) {
        expect(px, entity).toBeGreaterThanOrEqual(x - 0.01);
        expect(px, entity).toBeLessThanOrEqual(x + w + 0.01);
        expect(py, entity).toBeGreaterThanOrEqual(y - 0.01);
        expect(py, entity).toBeLessThanOrEqual(y + h + 0.01);
      }
    }
  });

  it("draw the stations in their shapes with their ports on the outline", () => {
    for (const entity of ["workflow", "factory"] as const) {
      const base = machinePartFor(entity)!;
      const L = (
        base.scenarios[0].extra as unknown as {
          layout: {
            x0: number;
            x1: number;
            ty: number;
            outs: readonly { y: number }[];
            ins: readonly { y: number }[];
          };
        }
      ).layout;
      const ports: [number, number][] =
        entity === "workflow"
          ? [[L.x0, L.ty], ...L.outs.map((o): [number, number] => [L.x1, o.y])]
          : [
              ...L.ins.map((o): [number, number] => [L.x0, o.y]),
              ...L.outs.map((o): [number, number] => [L.x1, o.y]),
            ];
      const frame = drawnFrame(partHtml(entity));
      expect(frame?.shape, entity).toBe(PART_FRAME[entity]);
      for (const p of ports)
        expect(outlineDistance(frame!.d, p), entity).toBeLessThan(0.6);
    }
  });

  it("the pointed frame keeps one shape wherever the ports sit, on its straight sides", () => {
    const bb = [200, 100, 260, 200] as const;
    const at = (w: number[], e: number[]) =>
      frameGeometry("point", bb, { w, e, top: [] }).outline;
    expect(at([200], [160, 200])).toBe(at([200], [140, 180, 220, 260]));
    const pts = outline(at([200], [140, 260]));
    const flat = (x: number) =>
      pts
        .filter(([px]) => px === x)
        .map(([, py]) => py)
        .sort((a, b) => a - b);
    for (const [x, ys] of [
      [bb[0], [200]],
      [bb[0] + bb[2], [140, 260]],
    ] as const) {
      const [lo, hi] = flat(x);
      for (const y of ys) {
        expect(y - 16).toBeGreaterThanOrEqual(lo);
        expect(y + 16).toBeLessThanOrEqual(hi);
      }
    }
  });

  it("add their still edge-colour details inside the frame", () => {
    const bb = [200, 105, 240, 190] as const;
    for (const shape of new Set(Object.values(PART_FRAME))) {
      if (shape === "box") continue;
      const { details } = frameGeometry(
        shape,
        bb,
        PART_ANCHORS["inference step"]
      );
      for (const d of details)
        for (const [px, py] of outline(d)) {
          expect(px, `${shape} ${d}`).toBeGreaterThan(bb[0]);
          expect(px).toBeLessThan(bb[0] + bb[2]);
          expect(py).toBeGreaterThan(bb[1]);
          expect(py).toBeLessThan(bb[1] + bb[3]);
        }
    }
  });
});

describe("the workflow parts' drawings", () => {
  it("render with palette roles and no inline motion in both themes", () => {
    const parts = [...new Set(FRAMED.map(partOf))];
    for (const theme of ["dark", "light"] as const) {
      if (theme === "light") document.documentElement.classList.add("light");
      for (const part of parts)
        for (const state of UNIVERSAL_STATES) {
          const html = partHtml(part, { kind: "state", state });
          expectPaletteOnly(html);
          expect(html, `${part} ${state}`).not.toMatch(
            /<animate\b|animation|transition/
          );
        }
    }
  });

  it("sources name no step hue outside the lamp cores and no literal colour", () => {
    const sources: Record<string, string> = {
      kit: kitSrc,
      frames: framesSrc,
      inference: inferenceSrc,
      structured: structuredSrc,
      execute: executeSrc,
      route: routeSrc,
      "human gate": humanGateSrc,
      "wait children": waitChildrenSrc,
      "run end": runEndSrc,
      workflow: workflowSrc,
      factory: factorySrc,
    };
    for (const [file, src] of Object.entries(sources)) {
      expect(src, file).not.toMatch(
        /["']step-(?:llm|structured|execute|route|human|wait|stop|finish)["']/
      );
      expect(src, file).not.toMatch(/#[0-9a-fA-F]{3,8}\b|\brgba?\(/);
    }
  });

  it("the workflow's lamp row draws no type mark", () => {
    const html = partHtml("workflow", { kind: "scenario", index: 0, t: 2 });
    expect(html).not.toContain("md-type-mark");
    expect(html.match(/md-step-lamp/g)?.length).toBe(3);
  });

  it("the factory's mini stations keep the box mark", () => {
    const def = machinePartFor("factory") as unknown as MachinePartDef;
    const { container } = render(
      <MachineDiagram label={def.part.name} labels={false}>
        <CatalogPart
          def={def}
          view={IDLE}
          labels={false}
          reducedMotion={false}
        />
      </MachineDiagram>
    );
    expect(container.querySelector(".md-workflow-mark")!.outerHTML).toContain(
      "md-mark-box"
    );
  });

  it("the legend shows no marks", () => {
    expect(render(<KindLegend />).container.innerHTML).not.toContain(
      "md-type-mark"
    );
  });
});
