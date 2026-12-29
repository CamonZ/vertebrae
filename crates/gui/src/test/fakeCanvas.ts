import { vi } from "vitest";

/** What was drawn with `fakeCanvas`. */
export interface Drawn {
  /** The canvases that asked for WebGL2. */
  shared: HTMLCanvasElement[];
  /** Grains per draw. */
  points: number[];
  /** `u_colors` of the last Aurora, as #rrggbb. */
  colors: string[];
}

const hex = (value: number) => Math.round(value * 255).toString(16).padStart(2, "0");

/** Canvases that accept every call. Restore the mocks afterwards. */
export function fakeCanvas({ webgl = true } = {}): Drawn {
  const drawn: Drawn = { shared: [], points: [], colors: [] };
  const gl = new Proxy({}, {
    get(_, name: string) {
      if (name === "POINTS") return -1;
      if (/^[A-Z_0-9]+$/.test(name)) return 0;
      if (name === "drawArrays") return (mode: number, _first: number, count: number) => { if (mode === -1) drawn.points.push(count); };
      if (name === "getUniformLocation") return (_program: unknown, uniform: string) => uniform;
      if (name === "uniform3fv") return (uniform: string, values: Float32Array) => {
        if (uniform !== "u_colors") return;
        drawn.colors = [0, 3, 6, 9].map((at) => `#${Array.from(values.slice(at, at + 3), hex).join("")}`);
      };
      return () => ({});
    },
  });
  let filled = "";
  const flat = new Proxy({}, {
    get: (_, name) => {
      // The renderer reads theme colors back from a pixel.
      if (name === "getImageData") return () => ({
        data: [...[1, 3, 5].map((at) => Number.parseInt(filled.slice(at, at + 2), 16) || 0), 255],
      });
      if (name === "measureText") return () => ({ width: 7, actualBoundingBoxAscent: 9 });
      return () => undefined;
    },
    set: (_, name, value) => {
      if (name === "fillStyle") filled = String(value);
      return true;
    },
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((function (this: HTMLCanvasElement, kind: string) {
    if (kind !== "webgl2") return flat;
    drawn.shared.push(this);
    return webgl ? gl : null;
  }) as unknown as HTMLCanvasElement["getContext"]);
  return drawn;
}
