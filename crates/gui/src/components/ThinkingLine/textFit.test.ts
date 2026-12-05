import { describe, expect, it } from "vitest";
import {
  FUTURISTIC_COMPACTING_PHRASES,
  FUTURISTIC_THINKING_PHRASES,
} from "../ChatWindow/thinkingPhrases";
import {
  ELLIPSIS,
  fitStatusText,
  normalizeStatusText,
  type MeasureText,
} from "./textFit";

/**
 * A proportional stand-in for a sans face at 13px: narrow i/l/t/., wide
 * m/w/M/W and capitals, roughly Geist's spread.
 */
const sansMeasure: MeasureText = (text) =>
  [...text].reduce((width, ch) => {
    if ("iljtf.,'!:;|".includes(ch)) return width + 3.5;
    if ("mwMW".includes(ch)) return width + 11;
    if (ch === " ") return width + 3.6;
    if (ch === ELLIPSIS) return width + 11;
    if (ch >= "A" && ch <= "Z") return width + 8.6;
    return width + 7;
  }, 0);

const PHRASES = [
  ...FUTURISTIC_THINKING_PHRASES,
  ...FUTURISTIC_COMPACTING_PHRASES,
].map(normalizeStatusText);

describe("fitStatusText", () => {
  it.each([160, 240])(
    "ends every curated phrase that overflows %ipx after a whole word",
    (width) => {
      let fitted = 0;
      for (const phrase of PHRASES) {
        const result = fitStatusText(phrase, width, sansMeasure);
        expect(sansMeasure(result)).toBeLessThanOrEqual(width);
        if (sansMeasure(phrase) <= width) {
          expect(result).toBe(phrase);
          continue;
        }
        fitted += 1;
        if (result === "") continue;
        expect(result.endsWith(ELLIPSIS)).toBe(true);
        const head = result.slice(0, -ELLIPSIS.length);
        // the kept text is whole words of the phrase: the next character in
        // the phrase is a word boundary, never the middle of a word
        expect(phrase.startsWith(head)).toBe(true);
        expect(phrase.charAt(head.length)).toMatch(/[\s,;:.…-]/u);
      }
      // the list really exercises the overflow path at this width
      expect(fitted).toBeGreaterThan(0);
    }
  );

  it("cuts the example from the ticket at a word, not mid-word", () => {
    const phrase = "Searching the archive between seconds…";
    const result = fitStatusText(phrase, 200, sansMeasure);
    expect(result).not.toContain("seco");
    expect(result).toMatch(/^Searching the archive( between)?…$/u);
  });

  it("returns text that fits unchanged and nothing rather than a broken word", () => {
    expect(fitStatusText("Thinking…", 200, sansMeasure)).toBe("Thinking…");
    expect(fitStatusText("Supercalifragilistic", 30, sansMeasure)).toBe("");
  });
});

describe("normalizeStatusText", () => {
  it("maps text onto the atlas character set", () => {
    expect(normalizeStatusText("“Don’t” — panic...")).toBe('"Don\'t" - panic…');
    expect(normalizeStatusText("emoji 🐙 gone\tand   spaced")).toBe(
      "emoji gone and spaced"
    );
  });
});
