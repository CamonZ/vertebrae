import { expect, it } from "vitest";
import { inTurn } from "./inTurn";

it("runs two at a time, skips what was aborted, and goes on after a failure", async () => {
  const signal = new AbortController().signal;
  const left = new AbortController();
  const started: string[] = [];
  const finish = new Map<string, (failed?: Error) => void>();
  const work = (name: string) => () =>
    new Promise<string>((resolve, reject) => {
      started.push(name);
      finish.set(name, (failed) => { if (failed) reject(failed); else resolve(name); });
    });

  const a = inTurn(signal, work("a"));
  const b = inTurn(signal, work("b"));
  const skipped = inTurn(left.signal, work("skipped"));
  const c = inTurn(signal, work("c"));
  expect(started).toEqual(["a", "b"]);

  left.abort();
  finish.get("a")?.(new Error("no"));
  await expect(a).rejects.toThrow("no");
  await expect(skipped).rejects.toThrow();
  expect(started).toEqual(["a", "b", "c"]);

  finish.get("b")?.();
  finish.get("c")?.();
  expect(await Promise.all([b, c])).toEqual(["b", "c"]);
});
