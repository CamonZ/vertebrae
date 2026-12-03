/**
 * Live work on a scene: the working overlay and a status line replace the
 * still and the live count; waiting steps keep their drawing; nothing moves
 * without a working run or under reduced motion.
 */
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { compileFlowOrThrow } from "./compile";
import { FlowDiagram } from "./FlowDiagram";
import type { PartWork } from "./partWork";
import type { FlowSpec } from "./spec";

const SPEC: FlowSpec = {
  version: 1,
  parts: [
    { id: "llm", kind: "inference step", props: { topology: true } },
    { id: "run", kind: "execute step", props: { topology: true } },
    { id: "typed", kind: "structured step", props: { topology: true } },
    { id: "gate", kind: "human gate", props: { topology: true } },
  ],
  rails: [
    { id: "a", from: "llm.out", to: "run.in" },
    { id: "b", from: "run.out", to: "typed.in" },
    { id: "c", from: "typed.out", to: "gate.in" },
  ],
};
const diagram = compileFlowOrThrow(SPEC).arrangements[0];
const minutesAgo = (m: number) => Date.now() - m * 60_000;

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

function scene(work: Record<string, PartWork>, reducedMotion = false) {
  const counts = new Map(
    Object.keys(work).map((id) => [id, { total: 1, running: 1 }])
  );
  return render(
    <FlowDiagram
      diagram={diagram}
      t={0}
      reducedMotion={reducedMotion}
      presentation={{ counts, work: new Map(Object.entries(work)) }}
    />
  ).container;
}
const part = (c: HTMLElement, id: string) =>
  c.querySelector(`[data-scene-part="${id}"]`)!;

describe("live work in a scene", () => {
  it("draws the overlay and status line in place of the live count", () => {
    const c = scene({
      llm: { runs: [{ status: "working", since: minutesAgo(12) }] },
      run: { runs: [{ status: "working", since: minutesAgo(3) }] },
    });
    for (const id of ["llm", "run"]) {
      expect(part(c, id).querySelector("[data-part-work=working]")).not.toBe(
        null
      );
      expect(part(c, id).querySelector(".md-live-count")).toBeNull();
    }
    expect(part(c, "llm").textContent).toContain("working 12m");
    expect(part(c, "run").textContent).toContain("working 3m");
    // A part with no work keeps its still and draws no overlay.
    expect(part(c, "typed").querySelector("[data-part-work]")).toBeNull();
  });

  it("several runs on a step fill the magazine and count by status", () => {
    const c = scene({
      typed: {
        runs: [
          { status: "working", since: minutesAgo(5) },
          { status: "working", since: minutesAgo(1) },
          { status: "queued" },
        ],
      },
    });
    expect(part(c, "typed").querySelector("[data-crowd=magazine]")).not.toBe(
      null
    );
    expect(part(c, "typed").textContent).toContain(
      "2 working · 1 queued · oldest 5m"
    );
  });

  it("a waiting gate keeps its drawing and only says how long", () => {
    const c = scene({
      gate: { runs: [{ status: "waiting", since: minutesAgo(47) }] },
    });
    const gate = part(c, "gate");
    expect(gate.querySelector("[data-part-work=waiting]")).not.toBeNull();
    expect(gate.querySelector("[data-crowd]")).toBeNull();
    expect(gate.textContent).toContain("1 waiting · 47m");
  });

  it("animates only working runs, and never under reduced motion", () => {
    const raf = vi.spyOn(window, "requestAnimationFrame");
    scene({ gate: { runs: [{ status: "waiting", since: minutesAgo(5) }] } });
    expect(raf).not.toHaveBeenCalled();
    cleanup();
    scene(
      { llm: { runs: [{ status: "working", since: minutesAgo(5) }] } },
      true
    );
    expect(raf).not.toHaveBeenCalled();
    cleanup();
    scene({ llm: { runs: [{ status: "working", since: minutesAgo(5) }] } });
    expect(raf).toHaveBeenCalled();
  });
});
