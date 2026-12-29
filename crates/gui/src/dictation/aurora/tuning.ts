/** How the Aurora looks. The development preview changes it; the app does not. */
export interface AuroraTuning {
  /** From the foot of the landscape to its crest, and where a grain comes loose. */
  colors: readonly [string, string, string, string];
  /** Dots per length, relative to the default. */
  density: number;
  /** Strength of the light around dots, from 0. */
  glow: number;
  /** How slowly the landscape follows the voice, from 0 to 1. */
  smoothing: number;
}

export const AURORA: AuroraTuning = {
  colors: ["#5685FF", "#A78BFA", "#F0ABFC", "#F8FAFF"],
  density: 1,
  glow: 1,
  smoothing: 0.5,
};

/** Red, green and blue of each color, from 0 to 1. */
export function colorStops({ colors }: AuroraTuning): Float32Array {
  return Float32Array.from(colors.flatMap((color) =>
    [1, 3, 5].map((at) => Number.parseInt(color.slice(at, at + 2), 16) / 255)));
}

/** The same numbers from 0 to 1 for the same seed. */
export function seededRandom(seed: number): () => number {
  let state = seed | 0;
  return () => {
    state = (state + 0x6d2b79f5) | 0;
    let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
    mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
    return ((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32;
  };
}
