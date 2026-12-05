/**
 * Status-text fitting for the thinking line. The line draws its phrase from a
 * glyph atlas (renderer.ts) that holds printable ASCII and "…", so text is
 * normalised to that set first; then it is fitted to the available width,
 * dropping whole words and ending with "…" so a phrase is never cut
 * mid-word. The DOM fallback uses the same fitted text, so both paths read
 * the same.
 */

export const ELLIPSIS = "…";

/** Characters the atlas can draw, besides printable ASCII. */
const REPLACEMENTS: Readonly<Record<string, string>> = {
  "‘": "'",
  "’": "'",
  "“": '"',
  "”": '"',
  "–": "-",
  "—": "-",
  " ": " ",
};

/**
 * Maps `text` onto the atlas character set: typographic quotes and dashes to
 * ASCII, "..." to "…", whitespace runs to one space, anything else outside
 * printable ASCII dropped. Iterates code points, so surrogate pairs are
 * dropped whole rather than split.
 */
export function normalizeStatusText(text: string): string {
  let out = "";
  for (const ch of text) {
    const mapped = REPLACEMENTS[ch] ?? ch;
    if (mapped === ELLIPSIS) out += ELLIPSIS;
    else if (/^\s$/.test(mapped)) out += " ";
    else {
      const code = mapped.codePointAt(0) ?? 0;
      if (code >= 32 && code <= 126) out += mapped;
    }
  }
  return out
    .replace(/\.\.\./g, ELLIPSIS)
    .replace(/ {2,}/g, " ")
    .trim();
}

/** Measures the rendered width of `text` in CSS pixels. */
export type MeasureText = (text: string) => number;

/**
 * The longest prefix of `text` that fits `maxWidth`, cut after a whole word
 * and ended with "…". Text that fits is returned unchanged. When not even the
 * first word fits, returns "" rather than a broken word: the line still shows
 * its effect and the real state stays in the status region.
 */
export function fitStatusText(
  text: string,
  maxWidth: number,
  measure: MeasureText
): string {
  if (!text || measure(text) <= maxWidth) return text;
  const words = text.split(" ");
  for (let n = words.length - 1; n > 0; n -= 1) {
    const head = words
      .slice(0, n)
      .join(" ")
      // a trailing ellipsis or punctuation would double up with ours
      .replace(/[\s,;:.…-]+$/u, "");
    if (!head) continue;
    const candidate = head + ELLIPSIS;
    if (measure(candidate) <= maxWidth) return candidate;
  }
  return "";
}

let measureContext: CanvasRenderingContext2D | null | undefined;

/**
 * Canvas text measurement in `font` (a CSS font shorthand). Falls back to an
 * average advance of 0.55em where no 2D canvas is available (jsdom).
 */
export function canvasMeasure(font: string, fontPx: number): MeasureText {
  measureContext ??= document.createElement("canvas").getContext("2d");
  const ctx = measureContext;
  if (!ctx || typeof ctx.measureText !== "function")
    return (text) => [...text].length * fontPx * 0.55;
  return (text) => {
    ctx.font = font;
    return ctx.measureText(text).width;
  };
}
