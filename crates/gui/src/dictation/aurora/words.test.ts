import { describe, expect, it } from "vitest";
import { reviseWords } from "./words";

/** The words that are new after each preview. */
function arrivals(...previews: string[]) {
  let words = reviseWords([], "");
  return previews.map((preview) => {
    const known = new Set(words.map(({ id }) => id));
    words = reviseWords(words, preview);
    expect(words.map(({ text }) => text).join(" ")).toBe(preview.trim().replace(/\s+/g, " "));
    expect(new Set(words.map(({ id }) => id)).size).toBe(words.length);
    return words.filter(({ id }) => !known.has(id)).map(({ text }) => text);
  });
}

describe("revising the words of a preview", () => {
  it("has only new words arrive", () => {
    expect(arrivals("remind me", "remind me to call", "remind me to call")).toEqual([["remind", "me"], ["to", "call"], []]);
  });

  it("keeps words around one that was heard wrong, inserted or left out", () => {
    expect(arrivals("open the fire now", "open the file now", "please open the file right now", "open file now"))
      .toEqual([["open", "the", "fire", "now"], ["file"], ["please", "right"], []]);
  });

  it("does not repeat a word for its capital or punctuation, but does for an accent", () => {
    expect(arrivals("el nino esta", "El niño está,", "El niño está, aquí.")).toEqual([["el", "nino", "esta"], ["niño", "está,"], ["aquí."]]);
    expect(arrivals("nin\u0303o", "niño")).toEqual([["nin\u0303o"], []]);
    expect(arrivals("a - b", "a — b")[1]).toEqual(["—"]);
  });

  it("tells repeated words apart", () => {
    expect(arrivals("no no", "no no no")).toEqual([["no", "no"], ["no"]]);
  });

  it("is quick for long previews that change everywhere", () => {
    const long = (word: string) => Array.from({ length: 5_000 }, (_, at) => `${word}${String(at)}`).join(" ");
    const started = performance.now();
    expect(arrivals(long("a"), `${long("a")} end`)[1]).toEqual(["end"]);
    expect(arrivals(long("a"), long("b"))[1]).toHaveLength(5_000);
    expect(performance.now() - started).toBeLessThan(2_000);
  });
});
