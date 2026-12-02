import { describe, expect, it } from "vitest";
import { splitRef } from "./geometry";

describe("splitRef", () => {
  it("splits on the first dot", () => {
    expect(splitRef("wf-1.step-a")).toEqual(["wf-1", "step-a"]);
  });
  it("keeps later dots in the step id", () => {
    expect(splitRef("wf.step.with.dots")).toEqual(["wf", "step.with.dots"]);
  });
});
