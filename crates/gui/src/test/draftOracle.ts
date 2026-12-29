import { expect } from "vitest";
import * as gs from "@hegeldev/hegel/generators";
import type { TestCase } from "@hegeldev/hegel";

/** Test support: draws drafts and checks insertions without the production arithmetic. */

export const WORDS = [
  "a", "a", "aa", "fix", "the bug", " ", "  ", "\n", "\t", ",", ".", "(", ")", "¿",
  "ñandú", "e\u0301", "日本", "שלום", "😀", "😁", "🌀", "👩‍💻", "🇪🇸",
];
export const TRANSCRIPTS = [
  "", " ", "\n\t ", "a", "hello", " hello  world ", "¿qué tal?", ", thanks", "e\u0301so", "😀 ok", "line\nbreak",
];

/** The compiler's library predates it; Node and WebKit have it. */
const { Segmenter } = Intl as unknown as {
  Segmenter: new (locale: string) => { segment: (text: string) => Iterable<{ index: number }> };
};

/** Every caret position, as a text field offers them. */
export function clusters(text: string): number[] {
  const starts = [...new Segmenter("en").segment(text)].map(({ index }) => index);
  return [...starts, text.length];
}

export function drawRange(tc: TestCase, text: string) {
  const stops = clusters(text);
  const [a, b] = [tc.draw(gs.sampledFrom(stops)), tc.draw(gs.sampledFrom(stops))];
  return { start: Math.min(a, b), end: Math.max(a, b) };
}

/** Checks that the draft is its untouched sides around the words and at most one space on each side. */
export function expectTranscript(
  draft: string,
  { left, right, transcript }: { left: string; right: string; transcript: string }
) {
  const words = transcript.trim();
  expect(draft.startsWith(left)).toBe(true);
  expect(draft.endsWith(right)).toBe(true);
  const middle = draft.slice(left.length, draft.length - right.length);
  expect([words, ` ${words}`, `${words} `, ` ${words} `]).toContain(middle);

  const spaced = { before: middle.startsWith(" "), after: middle.endsWith(" ") };
  if (/[\p{L}\p{M}\p{N}]$/u.test(left) && /^[\p{L}\p{N}]/u.test(words)) expect(spaced.before).toBe(true);
  if (/^[\p{L}\p{N}]/u.test(right) && /[\p{L}\p{M}\p{N}]$/u.test(words)) expect(spaced.after).toBe(true);
  if (/(^|\s)$/.test(left)) expect(spaced.before).toBe(false);
  if (/^(\s|$)/.test(right)) expect(spaced.after).toBe(false);
  return middle;
}
