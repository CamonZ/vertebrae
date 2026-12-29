import type { VoiceFrame } from "../../bindings";

export const BANDS = 64;
/** Two seconds of frames. */
export const HISTORY = 60;
/** Points across the landscape at which its height is known. */
export const COLUMNS = 128;
const FRAME_SECONDS = 1 / 30;
/** Without a frame for this long nothing is heard. */
const LATEST_SECONDS = 0.15;
/** How fast the trail above a falling crest sinks, in landscape heights a second. */
const TRAIL_FALL = 0.45;
const SETTLED = 0.004;

const clamp = (value: number) => Math.min(1, Math.max(0, value));

/** The low and high ends of the voice are away from the thin edges. */
const bandAt = (across: number) => clamp((across - 0.12) / 0.76) * (BANDS - 1);

/** Weights of the neighbors of a band, so that one pitch makes a hill. */
const HILL = [-4, -3, -2, -1, 0, 1, 2, 3, 4].map((offset) => ({ offset, weight: Math.exp(-(offset * offset) / 7) }));

/**
 * The shape that a voice gives the dots: loudness lifts the whole mound and
 * each pitch its own place in it. Starts and ends flat.
 */
export class VoiceLandscape {
  /** Height and trail of each column, from 0 to 255. */
  readonly columns = new Uint8Array(COLUMNS * 2);
  /** Level and flux of each band, in rows that are written in turn. */
  readonly history = new Uint8Array(BANDS * HISTORY * 2);
  /** The row written last. */
  row = 0;
  private readonly crest = new Float32Array(COLUMNS);
  private readonly trail = new Float32Array(COLUMNS);
  private readonly bands = new Float32Array(BANDS);
  private readonly heard = new Float32Array(BANDS);
  private level = 0;
  private heardLevel = 0;
  private sequence = 0;
  private sinceFrame = 0;
  private quietRows = HISTORY;

  constructor(public smoothing: number) {}

  hear(frame: VoiceFrame) {
    // An answer that was asked for twice, or that comes from before.
    if (frame.sequence <= this.sequence) return;
    this.sequence = frame.sequence;
    this.sinceFrame = 0;
    this.heardLevel = frame.level / 255;
    for (let band = 0; band < BANDS; band++) this.heard[band] = (frame.bands[band] ?? 0) / 255;
    this.remember(frame);
    this.quietRows = frame.level > 0 ? 0 : this.quietRows + 1;
  }

  /** Nothing more is heard, so it settles. */
  hush() {
    this.heardLevel = 0;
    this.heard.fill(0);
    this.sinceFrame = LATEST_SECONDS;
  }

  advance(seconds: number) {
    this.sinceFrame += seconds;
    if (this.sinceFrame > LATEST_SECONDS) {
      this.heardLevel = 0;
      this.heard.fill(0);
      // The past keeps moving on.
      while (this.sinceFrame > LATEST_SECONDS + FRAME_SECONDS) {
        this.sinceFrame -= FRAME_SECONDS;
        this.remember(null);
        this.quietRows += 1;
      }
    }

    const pace = 0.25 + 1.5 * this.smoothing;
    const toward = (now: number, target: number) => {
      const constant = (target > now ? 0.045 : 0.2) * pace;
      return now + (target - now) * (1 - Math.exp(-seconds / constant));
    };
    this.level = toward(this.level, this.heardLevel);
    this.bands.forEach((now, band) => { this.bands[band] = toward(now, this.heard[band] ?? 0); });

    for (let column = 0; column < COLUMNS; column++) {
      const height = this.heightAt((column + 0.5) / COLUMNS);
      const trail = Math.max(height, (this.trail[column] ?? 0) - TRAIL_FALL * seconds);
      this.crest[column] = height;
      this.trail[column] = trail;
      this.columns[column * 2] = Math.round(height * 255);
      this.columns[column * 2 + 1] = Math.round(trail * 255);
    }
  }

  /** Between the last row and the next, for the past to move smoothly. */
  get betweenRows() { return Math.min(this.sinceFrame / FRAME_SECONDS, 1); }

  get settled() {
    return this.quietRows >= HISTORY && this.trail.every((height) => height < SETTLED);
  }

  /** The height at a place from 0 to 1 across, also from 0 to 1. */
  crestAt(across: number) {
    return this.crest[Math.min(COLUMNS - 1, Math.floor(clamp(across) * COLUMNS))] ?? 0;
  }

  private heightAt(across: number) {
    const side = across * 2 - 1;
    const mound = Math.exp(-3.4 * side * side);
    const center = bandAt(across);
    let pitch = 0;
    let weights = 0;
    for (const { offset, weight } of HILL) {
      const band = Math.floor(center) + offset;
      const between = (this.bands[band] ?? 0) * (1 - (center % 1)) + (this.bands[band + 1] ?? 0) * (center % 1);
      pitch += between * weight;
      weights += weight;
    }
    pitch /= weights;
    const edge = clamp((1 - Math.abs(side)) / 0.12);
    return clamp(edge * this.level * (0.45 * mound + 1.05 * pitch * mound ** 0.4));
  }

  private remember(frame: VoiceFrame | null) {
    this.row = (this.row + 1) % HISTORY;
    const start = this.row * BANDS * 2;
    for (let band = 0; band < BANDS; band++) {
      this.history[start + band * 2] = frame?.bands[band] ?? 0;
      this.history[start + band * 2 + 1] = frame?.flux ?? 0;
    }
  }
}
