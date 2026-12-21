/**
 * How large each part is drawn in either row direction, over every
 * arrangement of the flow, so a part keeps its room when the toggle changes.
 */
import { apply, partTurn } from "../orientation";
import type { Point } from "../route";
import type { DiagramPart, DiagramRail, DiagramTimeline } from "./compile";
import { RING_PAD, partExtentLocal, union, type Box } from "./extent";
import { mustGet, nth } from "./fields";
import { longestRailLabel } from "./layout";
import type { RowDirection } from "./snake";
import type { SnakePart } from "./snakeGeometry";

export class Measures {
  private readonly drawings: readonly ReadonlyMap<string, DiagramPart>[];

  constructor(private readonly arrangements: readonly DiagramTimeline[]) {
    this.drawings = arrangements.map(
      (d) => new Map(d.parts.map((p) => [p.id, p]))
    );
  }

  part(id: string): DiagramPart {
    return mustGet(nth(this.drawings, 0), id);
  }

  extent(id: string, direction: RowDirection): Box {
    return union(
      this.drawings.map((parts) =>
        partExtentLocal({ ...mustGet(parts, id), direction })
      )
    );
  }

  width(id: string): Record<RowDirection, number> {
    const across = (direction: RowDirection) => {
      const { x0, x1 } = this.extent(id, direction);
      return x1 - x0;
    };
    return { right: across("right"), left: across("left") };
  }

  overhang(id: string): number {
    const { overhang = 0, scale } = this.part(id);
    return Math.max(0, overhang - RING_PAD) * scale;
  }

  snakePart(id: string, direction: RowDirection): SnakePart {
    const { ports, scale } = this.part(id);
    const entry = Object.values(ports).find((port) => port.side === "W");

    const extent = this.extent(id, direction);
    const axis = entry ? entry.local[1] * scale : (extent.y0 + extent.y1) / 2;
    return { extent, axis };
  }

  portAt(end: DiagramRail["from"], direction: RowDirection): Point {
    const { ports, scale } = this.part(end.part);
    const [x, y] = mustGet(new Map(Object.entries(ports)), end.port).local;
    return apply(partTurn(direction, scale), [x * scale, y * scale]);
  }

  labelOf(rail: string): string | undefined {
    return longestRailLabel(this.arrangements, rail);
  }
}
