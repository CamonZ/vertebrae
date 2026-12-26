import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ProjectNumbering } from "../../bindings";
import { numberedKeys, numberingHelp, prefixChange, shownPrefix } from "./numbering";

const TYPED = [null, "", "NEW", "OLD", "1ST"];

class FakeBackend {
  prefix: string | null;
  tickets: number;

  constructor(prefix: string | null, tickets: number) {
    this.prefix = prefix;
    this.tickets = tickets;
  }

  numbering(): ProjectNumbering {
    return { key_prefix: this.prefix, ticket_count: this.tickets };
  }

  set(prefix: string) {
    if (this.prefix !== null && this.tickets > 0) throw new Error("cannot be changed");
    if (prefix === "") {
      this.prefix = null;
      return;
    }
    if (!/^[A-Z][A-Z0-9]{0,9}$/.test(prefix)) throw new Error("bad format");
    this.prefix = prefix;
  }
}

test("the panel offers only changes the backend accepts, and keeps the prefix once tickets have it", () => {
  hegel.test((tc) => {
    const backend = new FakeBackend(
      tc.draw(gs.sampledFrom([null, "OLD"])),
      tc.draw(gs.integers({ minValue: 0, maxValue: 3 }))
    );
    let issued = backend.prefix !== null && backend.tickets > 0 ? backend.prefix : null;

    for (let step = tc.draw(gs.integers({ minValue: 1, maxValue: 10 })); step > 0; step--) {
      if (tc.draw(gs.booleans())) {
        backend.tickets += 1;
      } else {
        const numbering = backend.numbering();
        const prefix = shownPrefix(numbering, tc.draw(gs.sampledFrom(TYPED)), "orchard-notes");
        const change = prefixChange(numbering, prefix);

        expect(change === "confirm").toBe(change !== "none" && backend.tickets > 0);
        if (change !== "none") backend.set(prefix);
      }

      if (issued !== null) {
        expect(backend.prefix).toBe(issued);
        expect(shownPrefix(backend.numbering(), "NEW", "orchard-notes")).toBe(issued);
      }
      if (backend.prefix !== null && backend.tickets > 0) issued = backend.prefix;
    }
  });
});

test("the help never promises a later change to a project with tickets", () => {
  hegel.test((tc) => {
    const numbering = {
      key_prefix: tc.draw(gs.sampledFrom([null, "OLD"])),
      ticket_count: tc.draw(gs.integers({ minValue: 1, maxValue: 50 })),
    };

    expect(numberingHelp(numbering, numbering.key_prefix ?? "NEW")).toMatch(/can’t change/);
  });
});

test("the confirmation names the exact keys", () => {
  expect(numberedKeys("ON", 1)).toBe("ON-1");
  expect(numberedKeys("ON", 12)).toBe("ON-1 to ON-12");
});
