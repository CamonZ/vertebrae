import { expect, test } from "vitest";

const stylesheets = import.meta.glob<string>("./**/*.css", { query: "?raw", import: "default", eager: true });
const components = import.meta.glob<string>(["./**/*.tsx", "!./**/*.test.tsx"], {
  query: "?raw",
  import: "default",
  eager: true,
});

const TOKEN = /^var\(--(?:radius-(?:mark|md|inner|lg|xl|full)|r-(?:md|lg|xl|full)|comment-radius(?:, var\(--radius-lg\))?)\)$/;
const SHAPE = /^(?:0|1px|2px|50%|inherit)$/;
const RADIUS = /border-radius:\s*([^;]+);/g;
const UTILITY = /(?<![\w-])rounded(?:-(?:xs|sm|md|lg|xl|2xl|3xl))?(?=[ "`]).*(?:\bborder\b|\bpx-|\btext-|\bbg-)/;

const cornersOf = (value: string) => value.replace(" !important", "").split(/(?<!,) /);
const isNormal = (value: string) => cornersOf(value).every((corner) => TOKEN.test(corner) || SHAPE.test(corner));

test("stylesheets round corners with a radius token, or draw a bar, a dot or a square edge", () => {
  const offenders = Object.entries(stylesheets).flatMap(([path, css]) =>
    [...css.matchAll(RADIUS)].flatMap(([, value = ""]) => (isNormal(value.trim()) ? [] : [`${path}: ${value}`]))
  );

  expect(offenders).toEqual([]);
});

test("components round corners with a radius token, not a Tailwind size", () => {
  const offenders = Object.entries(components).flatMap(([path, source]) =>
    source
      .split("\n")
      .filter((line) => !line.trimStart().startsWith("*") && UTILITY.test(line))
      .map((line) => `${path}: ${line.trim()}`)
  );

  expect(offenders).toEqual([]);
});
