import { expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ProjectNumbering } from "../../bindings";
import { numberedKeys, numberingHelp, prefixChange, shownPrefix } from "./numbering";

const TYPED = [null, "", "NEW", "OLD", "1ST"];

class FakeBackend {
  prefix: string | null;
  tickets: number;
  locked: boolean;

  constructor(prefix: string | null, tickets: number, locked: boolean) {
    this.prefix = prefix;
    this.tickets = tickets;
    this.locked = locked;
  }

  numbering(): ProjectNumbering {
    return { key_prefix: this.prefix, key_prefix_locked: this.locked, ticket_count: this.tickets };
  }

  set(prefix: string) {
    if (this.locked) throw new Error("cannot be changed");
    if (prefix === "") {
      this.prefix = null;
      return;
    }
    if (!/^[A-Z][A-Z0-9]{0,9}$/.test(prefix)) throw new Error("bad format");
    this.prefix = prefix;
    if (this.tickets > 0) this.locked = true;
  }
}

function applyStep(backend: FakeBackend, event: "add" | "deleteAll" | "edit", typed: string | null) {
  if (event === "add") {
    backend.tickets += 1;
    if (backend.prefix !== null) backend.locked = true;
    return;
  }
  if (event === "deleteAll") {
    backend.tickets = 0;
    return;
  }
  const numbering = backend.numbering();
  const nextPrefix = shownPrefix(numbering, typed, "orchard-notes");
  const change = prefixChange(numbering, nextPrefix);

  expect(change === "confirm").toBe(change !== "none" && backend.tickets > 0);
  if (change !== "none") backend.set(nextPrefix);
}

test("the panel offers only changes the backend accepts, and keeps the prefix once Sacrum locks it", () => {
  hegel.test((tc) => {
    const prefix = tc.draw(gs.sampledFrom([null, "OLD"]));
    const tickets = tc.draw(gs.integers({ minValue: 0, maxValue: 3 }));
    const locked = prefix !== null && tc.draw(gs.booleans());
    const backend = new FakeBackend(prefix, tickets, locked);
    let issued = backend.locked ? backend.prefix : null;

    for (let step = tc.draw(gs.integers({ minValue: 1, maxValue: 10 })); step > 0; step--) {
      const event = tc.draw(gs.sampledFrom(["add", "deleteAll", "edit"] as const));
      const typed = event === "edit" ? tc.draw(gs.sampledFrom(TYPED)) : null;
      applyStep(backend, event, typed);

      if (issued !== null) {
        expect(backend.prefix).toBe(issued);
        expect(shownPrefix(backend.numbering(), "NEW", "orchard-notes")).toBe(issued);
      }
      if (backend.locked) issued = backend.prefix;
    }
  });
});

test("the help never promises a later change to a project with tickets", () => {
  hegel.test((tc) => {
    const numbering: ProjectNumbering = {
      key_prefix: tc.draw(gs.sampledFrom([null, "OLD"])),
      key_prefix_locked: tc.draw(gs.booleans()),
      ticket_count: tc.draw(gs.integers({ minValue: 1, maxValue: 50 })),
    };

    const help = numberingHelp(numbering, numbering.key_prefix ?? "NEW");
    expect(help).toMatch(numbering.key_prefix_locked ? /locked/ : /can’t change/);
  });
});

test("the confirmation names the exact keys", () => {
  expect(numberedKeys("ON", 1)).toBe("ON-1");
  expect(numberedKeys("ON", 12)).toBe("ON-1 to ON-12");
});
