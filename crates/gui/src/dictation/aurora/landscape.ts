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

/** How much of the light of a band its neighbors get, so that one pitch lights a whole hill. */
const SPILL = [1, 0.85, 0.5];
/** Without a pitch at least this strong the hills shrink. */
const FAINT = 0.1;

/**
 * The shape that a voice gives the dots: loudness decides how high the hills
 * are and the strength of each pitch, compared with the strongest, where they
 * are. Equally loud pitches are equally high. Starts and ends flat.
 */
export class VoiceLandscape {
  /** Height and trail of each column, from 0 to 255. */
  readonly columns = new Uint8Array(COLUMNS * 2);
  /** Light and highlight of each band, from its level and the flux, in rows that are written in turn. */
  readonly history = new Uint8Array(BANDS * HISTORY * 2);
  /** The row written last. */
  row = 0;
  private readonly crest = new Float32Array(COLUMNS);
  private readonly trail = new Float32Array(COLUMNS);
  private readonly bands = new Float32Array(BANDS);
  /** The bands as hills. */
  private readonly hills = new Float32Array(BANDS);
  private strongest = 0;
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

    this.raiseHills();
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

  private raiseHills() {
    for (let band = 0; band < BANDS; band++) {
      // The strongest and not the sum, or a pitch in one band would be lower than one across several.
      this.hills[band] = HILL.reduce((most, { offset, weight }) => Math.max(most, (this.bands[band + offset] ?? 0) * weight), 0);
    }
    this.strongest = Math.max(...this.hills);
  }

  private heightAt(across: number) {
    const side = across * 2 - 1;
    const mound = Math.exp(-3.4 * side * side);
    const place = bandAt(across);
    const below = Math.floor(place);
    const hill = (this.hills[below] ?? 0) * (1 - (place % 1)) + (this.hills[below + 1] ?? 0) * (place % 1);
    // To a power, so that valleys stay open between the pitches of speech.
    const pitch = (hill / Math.max(this.strongest, FAINT)) ** 2.5;
    const edge = clamp((1 - Math.abs(side) - 0.08) / 0.16);
    return clamp(edge * this.level * (0.16 * mound + pitch));
  }

  private remember(frame: VoiceFrame | null) {
    this.row = (this.row + 1) % HISTORY;
    const start = this.row * BANDS * 2;
    const level = (band: number) => frame?.bands[band] ?? 0;
    for (let band = 0; band < BANDS; band++) {
      const light = SPILL.reduce((most, share, away) => Math.max(most, share * level(band - away), share * level(band + away)), 0);
      this.history[start + band * 2] = Math.round(light);
      // Only the pitches that are there flash.
      this.history[start + band * 2 + 1] = Math.round(((frame?.flux ?? 0) * light) / 255);
    }
  }
}
