export interface Point { x: number; y: number }

/** Where a word is on the stage, in CSS pixels. */
export interface Place extends Point { width: number; height: number }

interface Grain {
  /** Where it ends, relative to its word. */
  end: Point;
  start: Point;
  born: number;
  seed: number;
}

interface Flight {
  born: number;
  place: Place;
  grains: Grain[];
}

/** Numbers per grain in the buffer: start, bend, end, birth and seed. */
export const GRAIN_FLOATS = 8;
export const MOST_GRAINS = 1_600;
const MOST_FLIGHTS = 48;
/** Seconds that one grain is on its way, and that it glows after it arrived. */
export const TRAVEL = 0.62;
export const AFTERGLOW = 0.22;
/** The first letters form first. */
const SWEEP = 0.24;
const JITTER = 0.09;
/** Words that arrive together form one after the other. */
const NEXT_WORD = 0.07;
const LONGEST_WAIT = 0.5;
const REVEAL = { from: TRAVEL * 0.8, to: TRAVEL + SWEEP + JITTER };
const TOTAL = REVEAL.to + AFTERGLOW;

/** Grains on their way from the landscape to the words they become. */
export class WordFlights {
  private readonly flights = new Map<number, Flight>();
  private waiting = { since: -1, words: 0 };
  /** Whether `write` has something new. */
  changed = false;

  constructor(private readonly random: () => number) {}

  /** Sends grains to `ends`, which are relative to the word's place. */
  launch(word: number, now: number, place: Place, ends: Point[], from: () => Point) {
    if (this.waiting.since !== now) this.waiting = { since: now, words: 0 };
    const born = now + Math.min(this.waiting.words++ * NEXT_WORD, LONGEST_WAIT);
    const room = this.flights.size < MOST_FLIGHTS ? MOST_GRAINS - this.grains : 0;
    const grains = ends.slice(0, room).map((end): Grain => ({
      end,
      start: from(),
      born: born + (end.x / Math.max(place.width, 1)) * SWEEP + this.random() * JITTER,
      seed: this.random(),
    }));
    if (grains.length === 0) return;
    this.flights.set(word, { born, place, grains });
    this.changed = true;
  }

  /** The words that are still forming. */
  get words() { return [...this.flights.keys()]; }

  get grains() {
    let count = 0;
    for (const { grains } of this.flights.values()) count += grains.length;
    return count;
  }

  /** The text was laid out again. */
  move(word: number, place: Place) {
    const flight = this.flights.get(word);
    if (!flight || (flight.place.x === place.x && flight.place.y === place.y)) return;
    flight.place = place;
    this.changed = true;
  }

  drop(word: number) {
    if (this.flights.delete(word)) this.changed = true;
  }

  /** How far a word's text has appeared, from 0 to 1. */
  shown(word: number, now: number) {
    const flight = this.flights.get(word);
    if (!flight) return 1;
    const part = Math.min(1, Math.max(0, (now - flight.born - REVEAL.from) / (REVEAL.to - REVEAL.from)));
    return part * part * (3 - 2 * part);
  }

  /** Forgets the words that are complete and returns them. */
  land(now: number): number[] {
    const landed = [...this.flights].filter(([, { born }]) => now - born > TOTAL).map(([word]) => word);
    landed.forEach((word) => { this.drop(word); });
    return landed;
  }

  /** Writes all grains into a buffer for the GPU and returns their number. */
  write(buffer: Float32Array): number {
    let at = 0;
    for (const { place, grains } of this.flights.values()) {
      for (const { start, end, born, seed } of grains) {
        const [x, y] = [place.x + end.x, place.y + end.y];
        // Up first and then along the line, as a jet of sand would.
        const bend = { x: start.x + (x - start.x) * (0.3 + 0.25 * seed), y: Math.max(3, y - 4 - 10 * seed) };
        buffer.set([start.x, start.y, bend.x, bend.y, x, y, born, seed], at);
        at += GRAIN_FLOATS;
      }
    }
    this.changed = false;
    return at / GRAIN_FLOATS;
  }
}

/** Points on the strokes of a word, relative to its place. */
export function strokePoints(text: string, font: string, { width, height }: Place, random: () => number): Point[] {
  const count = Math.min(110, Math.max(24, text.length * 13));
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.ceil(width));
  canvas.height = Math.max(1, Math.ceil(height));
  const context = canvas.getContext("2d", { willReadFrequently: true });
  const inked: Point[] = [];
  if (context) {
    context.font = font;
    context.textBaseline = "middle";
    context.fillText(text, 0, height / 2);
    const { data } = context.getImageData(0, 0, canvas.width, canvas.height);
    for (let at = 3; at < data.length; at += 4) {
      const pixel = (at - 3) / 4;
      if ((data[at] ?? 0) > 110) inked.push({ x: pixel % canvas.width, y: Math.floor(pixel / canvas.width) });
    }
  }
  return Array.from({ length: count }, () =>
    inked[Math.floor(random() * inked.length)] ?? { x: random() * width, y: height * (0.3 + 0.4 * random()) });
}
