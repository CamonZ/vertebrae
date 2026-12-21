import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { normalizePrefix, prefixHelp, prefixProblem, suggestPrefix } from "./ticketPrefix";

const LETTERS = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
const DIGITS = "0123456789";

function backendAccepts(prefix: string) {
  const startsWithLetter = prefix !== "" && LETTERS.includes(prefix.charAt(0));
  const allowed = Array.from(prefix).every((character) => (LETTERS + DIGITS).includes(character));

  return prefix.length <= 10 && startsWithLetter && allowed;
}

test("a suggested prefix is always one the backend accepts, or none", () => {
  hegel.test((tc) => {
    const suggested = suggestPrefix(tc.draw(gs.text({ maxSize: 60 })));

    expect(suggested === "" || backendAccepts(suggested)).toBe(true);
  });
});

test("a prefix has a problem exactly when the backend would reject it", () => {
  const characters = gs.sampledFrom(["a", "Z", "7", "-", " ", "É", "ß"]);

  hegel.test((tc) => {
    const typed = tc.draw(gs.arrays(characters, { maxSize: 12 })).join("");
    const prefix = normalizePrefix(typed);

    expect(prefixProblem(prefix) === undefined).toBe(prefix === "" || backendAccepts(prefix));
    expect(normalizePrefix(prefix)).toBe(prefix);
  });
});

test("several words suggest their initials, however they are separated", () => {
  const words = gs.arrays(gs.sampledFrom(["orchard", "Notes", "éclair", "API"]), { minSize: 2, maxSize: 10 });
  const separators = gs.sampledFrom([" ", "-", "_", ".", " - "]);

  hegel.test((tc) => {
    const drawn = tc.draw(words);
    const initials = drawn.map((word) => ({ o: "O", N: "N", é: "E", A: "A" })[word.charAt(0)]).join("");

    expect(suggestPrefix(drawn.join(tc.draw(separators)))).toBe(initials);
  });
});

test.each([
  ["vertebrae", "VER"],
  ["code-intelligence", "CI"],
  ["go", "GO"],
  ["2048", ""],
  ["3d printer", "P"],
  ["日本", ""],
])("%s suggests “%s”", (name, prefix) => {
  expect(suggestPrefix(name)).toBe(prefix);
});

test("the help shows real keys only when tickets will get them", () => {
  const existing = [undefined, { slug: "alpha", key_prefix: null }];

  for (const project of existing) {
    expect(prefixHelp("ON", project)).toContain("ON-1, ON-2");
    expect(prefixHelp("", project)).not.toContain("-1");
  }
  expect(prefixHelp("VTB", { slug: "alpha", key_prefix: "VTB" })).toContain("already numbers its tickets VTB-1");
});
