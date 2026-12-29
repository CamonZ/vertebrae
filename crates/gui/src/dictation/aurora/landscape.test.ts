import { describe, expect, it } from "vitest";
import type { VoiceFrame } from "../../bindings";
import { BANDS, COLUMNS, VoiceLandscape } from "./landscape";
import { VOICES } from "./preview/script";

const FRAME = 1 / 30;
const shape = (landscape: VoiceLandscape) => Array.from({ length: COLUMNS }, (_, at) => landscape.crestAt((at + 0.5) / COLUMNS));
const top = (heights: number[]) => Math.max(...heights);
const summit = (heights: number[]) => heights.indexOf(top(heights)) / COLUMNS;

function after(frames: VoiceFrame[], smoothing = 0.5) {
  const landscape = new VoiceLandscape(smoothing);
  for (const frame of frames) {
    landscape.hear(frame);
    landscape.advance(FRAME);
  }
  return landscape;
}
/** The same tone for a second. */
const tone = (frame: VoiceFrame | undefined) =>
  Array.from({ length: 30 }, (_, index): VoiceFrame => ({ level: 0, flux: 0, bands: [], ...frame, sequence: index + 1 }));

describe("the landscape of a voice", () => {
  it("is flat in silence, rises with speech and settles again", () => {
    const landscape = after(VOICES.speech.slice(0, 30));
    expect(top(shape(landscape))).toBe(0);
    expect(landscape.settled).toBe(true);
    const speaking = after(VOICES.speech.slice(0, 60));
    expect(top(shape(speaking))).toBeGreaterThan(0.3);
    expect(speaking.settled).toBe(false);
    speaking.hush();
    for (let frame = 0; frame < 75; frame++) speaking.advance(FRAME);
    expect(top(shape(speaking))).toBeLessThan(0.01);
    expect(speaking.settled).toBe(true);
    expect(speaking.history.every((value) => value === 0)).toBe(true);
  });

  it("has its summit where the pitch is, for tones of the same loudness", () => {
    const [low, middle, high] = [20, 60, 100].map((at) => shape(after(tone(VOICES.sweep[at])))) as [number[], number[], number[]];
    expect(VOICES.sweep[20]?.level).toBe(VOICES.sweep[100]?.level);
    expect(summit(low)).toBeLessThan(summit(middle) - 0.1);
    expect(summit(middle)).toBeLessThan(summit(high) - 0.1);
  });

  it("raises equally loud tones equally high, alone and two at once", () => {
    const toneAt = (seconds: number) => shape(after(VOICES.tones.slice(Math.round((seconds - 0.7) * 30), seconds * 30)));
    const [low, middle, high, pair] = [0.7, 2.2, 3.7, 5.2].map(toneAt) as [number[], number[], number[], number[]];
    expect(summit(low)).toBeLessThan(summit(middle) - 0.1);
    expect(summit(middle)).toBeLessThan(summit(high) - 0.1);
    for (const heights of [low, middle, high, pair]) {
      expect(top(heights)).toBeGreaterThan(0.6);
      // Nothing else stands out.
      expect(heights.filter((height) => height > 0.3).length).toBeLessThan(COLUMNS * 0.25);
    }
    const [left, right] = [pair.slice(0, COLUMNS / 2), pair.slice(COLUMNS / 2)];
    const valley = Math.min(...pair.slice(left.indexOf(top(left)), COLUMNS / 2 + right.indexOf(top(right))));
    expect(Math.abs(top(left) - top(right))).toBeLessThan(0.15);
    expect(valley).toBeLessThan(0.25 * Math.min(top(left), top(right)));
  });

  it("moves its summit to the right all through a rising tone", () => {
    const landscape = new VoiceLandscape(0.5);
    const summits = VOICES.sweep.flatMap((frame, index) => {
      landscape.hear(frame);
      landscape.advance(FRAME);
      return index % 15 === 14 ? [summit(shape(landscape))] : [];
    });
    expect(summits).toHaveLength(8);
    summits.slice(1).forEach((place, index) => { expect(place).toBeGreaterThan((summits[index] ?? 1) + 0.04); });
  });

  it("remembers the light of each band and flashes only where there is sound", () => {
    const bands = Array.from({ length: BANDS }, (_, band) => (band === 20 ? 200 : 0));
    const { history, row } = after([{ sequence: 1, level: 150, flux: 255, bands }]);
    const texel = (band: number) => Array.from(history.slice((row * BANDS + band) * 2, (row * BANDS + band) * 2 + 2));
    expect(texel(20)).toEqual([200, 200]);
    expect(texel(21)).toEqual([170, 170]);
    expect(texel(40)).toEqual([0, 0]);
  });

  it("is higher for louder speech and follows it more slowly when smoother", () => {
    const loud = tone(VOICES.sweep[60]);
    const quiet = loud.map((frame) => ({ ...frame, level: 60 }));
    expect(top(shape(after(loud)))).toBeGreaterThan(top(shape(after(quiet))) * 1.5);
    expect(top(shape(after(loud.slice(0, 2), 0)))).toBeGreaterThan(top(shape(after(loud.slice(0, 2), 1))) * 1.3);
  });

  it("leaves a trail above a falling crest", () => {
    const landscape = after(tone(VOICES.sweep[60]));
    landscape.hush();
    for (let frame = 0; frame < 10; frame++) landscape.advance(FRAME);
    const at = Math.round(COLUMNS * summit(shape(landscape))) * 2;
    expect(landscape.columns[at + 1]).toBeGreaterThan((landscape.columns[at] ?? 0) + 20);
  });

  it("ignores repeated and earlier frames", () => {
    const [first, second] = VOICES.speech.slice(50, 52) as [VoiceFrame, VoiceFrame];
    const landscape = after([second]);
    const { row } = landscape;
    landscape.hear(second);
    landscape.hear(first);
    expect(landscape.row).toBe(row);
  });
});
