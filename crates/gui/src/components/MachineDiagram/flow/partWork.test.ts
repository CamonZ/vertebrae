import { describe, expect, it } from "vitest";
import { partWorkView, type PartRun } from "./partWork";

const NOW = 1_000_000_000_000;
const ago = (s: number) => NOW - s * 1000;
const text = (runs: readonly (readonly [string, ...unknown[]])[]) =>
  runs.map((r) => r[0]).join("");
const view = (runs: PartRun[], extra = {}, reduced = false) =>
  partWorkView({ runs, ...extra }, NOW, reduced);

describe("live work on a part", () => {
  it("one working run says how long it has been at the step", () => {
    const v = view([{ status: "working", since: ago(735) }]);
    expect(v.single).toBe(true);
    expect(v.animating).toBe(true);
    expect(text(v.status)).toBe("working 12m");
    expect(v.tasks[0].elapsed).toBe(735);
  });

  it("says quiet only after activity was seen and then stopped", () => {
    expect(
      text(
        view([{ status: "working", since: ago(735), activity: [ago(255)] }])
          .status
      )
    ).toBe("working 12m · quiet 4m");
    // No activity reported: not called quiet.
    expect(text(view([{ status: "working", since: ago(735) }]).status)).toBe(
      "working 12m"
    );
    expect(
      view([{ status: "working", since: ago(600), activity: [ago(30)] }])
        .tasks[0].activity
    ).toEqual([570]);
  });

  it("an entry time not known yet reads just working", () => {
    expect(text(view([{ status: "working" }]).status)).toBe("working");
  });

  it("several runs count by status, oldest first", () => {
    const v = view([
      { status: "working", since: ago(20) },
      { status: "working", since: ago(735) },
      { status: "queued" },
      { status: "queued" },
    ]);
    expect(v.single).toBe(false);
    expect(v.tasks.map((t) => t.elapsed)).toEqual([735, 20]);
    expect(text(v.status)).toBe("2 working · 2 queued · oldest 12m");
  });

  it("shows failures once the host reports them", () => {
    const v = view([{ status: "working", since: ago(60) }], { failed: 2 });
    expect(v.single).toBe(false);
    expect(text(v.status)).toBe("1 working · 2 failed · oldest 1m");
  });

  it("waiting runs only say how long, and nothing moves", () => {
    const one = view([{ status: "waiting", since: ago(2830) }]);
    expect(text(one.status)).toBe("1 waiting · 47m");
    expect(one.animating).toBe(false);
    expect(
      text(
        view([
          { status: "waiting", since: ago(2830) },
          { status: "waiting", since: ago(7990) },
        ]).status
      )
    ).toBe("2 waiting · oldest 2h 13m");
    expect(text(view([{ status: "queued" }]).status)).toBe("1 queued");
  });

  it("a card riding in animates briefly; reduced motion never animates", () => {
    expect(
      view([{ status: "queued" }], { arrivedAt: ago(0.2) }).animating
    ).toBe(true);
    expect(view([{ status: "queued" }], { arrivedAt: ago(3) }).animating).toBe(
      false
    );
    expect(
      view([{ status: "working", since: ago(60) }], {}, true).animating
    ).toBe(false);
  });
});
