/**
 * usePlaceOnPr's answers follow the query shown: a check still out says
 * "checking", a superseded check never answers for the current one, and a
 * failed check is "unavailable" rather than "push them".
 */
import { act, renderHook } from "@testing-library/react";
import { expect, it } from "vitest";
import type { MappedReviewRange } from "../../../../bindings";
import { usePlaceOnPr, type PlaceQuery } from "./usePlaceOnPr";

type Mapped = Pick<MappedReviewRange, "status" | "startLine" | "line">;

function deferredQuery(path: string) {
  let resolve!: (mapped: Mapped) => void;
  let reject!: (error: Error) => void;
  const promise = new Promise<Mapped>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  const query: PlaceQuery = { path, side: "RIGHT", map: () => promise };
  return { query, resolve, reject };
}

const OPEN = (line: number): Mapped => ({
  status: "open",
  startLine: null,
  line,
});

it("answers only for the query shown, even when an older check answers last", async () => {
  const a = deferredQuery("a.rs");
  const b = deferredQuery("b.rs");
  const { result, rerender } = renderHook(
    ({ query }: { query: PlaceQuery | null }) => usePlaceOnPr(query),
    { initialProps: { query: a.query as PlaceQuery | null } }
  );
  expect(result.current).toEqual({ kind: "checking" });

  rerender({ query: b.query });
  expect(result.current).toEqual({ kind: "checking" });
  await act(async () => { b.resolve(OPEN(4)); });
  expect(result.current).toEqual({
    kind: "published",
    place: { path: "b.rs", side: "RIGHT", startLine: null, line: 4 },
  });
  // A's check answers late: B's place stands.
  await act(async () => { a.resolve(OPEN(9)); });
  expect(result.current).toMatchObject({ place: { path: "b.rs", line: 4 } });

  rerender({ query: null });
  expect(result.current).toBeNull();
});

it("reads a failed check as unavailable, and a changed line as unpublished", async () => {
  const failing = deferredQuery("a.rs");
  const { result, rerender } = renderHook(
    ({ query }: { query: PlaceQuery }) => usePlaceOnPr(query),
    { initialProps: { query: failing.query } }
  );
  await act(async () => { failing.reject(new Error("bad object")); });
  expect(result.current).toEqual({ kind: "unavailable" });

  const changed = deferredQuery("a.rs");
  rerender({ query: changed.query });
  expect(result.current).toEqual({ kind: "checking" });
  await act(async () =>
    { changed.resolve({ status: "outdated", startLine: null, line: null }); }
  );
  expect(result.current).toEqual({ kind: "unpublished" });
});
