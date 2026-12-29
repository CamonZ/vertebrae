import type { Palette } from "./palette";

/** How the Aurora looks. The preview changes it; the app does not. */
export interface AuroraTuning {
  /** "accent" follows the accent and theme of the app. */
  colors: Palette | "accent";
  /** Dots per length, relative to the default. */
  density: number;
  /** Strength of the light around dots, from 0. */
  glow: number;
  /** How slowly the landscape follows the voice, from 0 to 1. */
  smoothing: number;
}

export const AURORA: AuroraTuning = {
  colors: "accent",
  density: 1,
  glow: 1,
  smoothing: 0.5,
};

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
