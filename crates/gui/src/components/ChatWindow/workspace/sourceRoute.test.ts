import { expect, it } from "vitest";
import { revealOf } from "./sourceRoute";

it("reveals the lines a reference names in the working copy", () => {
  expect(revealOf({ path: "f.ts", line: 3, endLine: 5, nonce: 4 })).toEqual({ path: "f.ts", line: 3, endLine: 5, nonce: 4 });
  expect(revealOf({ path: "f.ts", line: 3, side: "new", nonce: 1 })).toEqual({ path: "f.ts", line: 3, endLine: 3, nonce: 1 });
  expect(revealOf({ path: "f.ts", line: 9, endLine: 2, nonce: 1 })).toMatchObject({ line: 9, endLine: 9 });
});

it("opens a file without lines, or with lines from before the change, at none", () => {
  expect(revealOf({ path: "f.ts", nonce: 1 })).toBeNull();
  expect(revealOf({ path: "f.ts", line: 3, side: "old", nonce: 1 })).toBeNull();
});
