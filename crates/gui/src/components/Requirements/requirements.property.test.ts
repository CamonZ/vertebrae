import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { CapabilityKind, MachinePreview, PlacementPolicy } from "../../bindings";
import { CommandResultError } from "../../query/commandResult";
import { explainEnforcement, explainMachine, gapIn, saveErrorMessage, withKind } from "./requirements";

const KINDS: CapabilityKind[] = ["os", "tool", "service", "provider", "harness"];

describe("requirements", () => {
  test("a form has a gap exactly when something was left empty", () => {
    hegel.test((tc) => {
      const drawBroken = () => tc.draw(gs.integers({ minValue: 0, maxValue: 9 })) === 0;
      let broken = false;
      const flaw = <T,>(good: T, bad: T): T => {
        const isBad = drawBroken();
        broken ||= isBad;
        return isBad ? bad : good;
      };

      const count = () => Array.from({ length: tc.draw(gs.integers({ minValue: 0, maxValue: 3 })) });
      const policy: PlacementPolicy = {
        repository_ids: [],
        requirements: count().map(() => ({
          any_of: [{ kind: "tool", name: flaw("rust", "  "), minimum_version: null, below_version: null }],
        })),
        resources: count().map(() => ({
          name: flaw("accelerator:cuda", "accelerator: "),
          amount: flaw(4, tc.draw(gs.sampledFrom([0, -1, 1.5, Number.NaN]))),
        })),
      };

      expect(gapIn(policy) !== null).toBe(broken);
    });
  });

  test("only tools and services keep their versions when the kind changes", () => {
    for (const kind of KINDS) {
      const changed = withKind({ kind: "tool", name: "rust", minimum_version: "1.85", below_version: "2" }, kind);
      const versioned = kind === "tool" || kind === "service";
      expect(changed).toEqual({
        kind,
        name: "rust",
        minimum_version: versioned ? "1.85" : null,
        below_version: versioned ? "2" : null,
      });
    }
  });

  test("the explained rule differs exactly where Sacrum's does", () => {
    const explain = (locations: boolean, capabilities: boolean) => explainEnforcement({ locations, capabilities });

    expect(explain(true, true)).toBe(explain(false, true));
    expect(new Set([explain(false, false), explain(true, false), explain(false, true)]).size).toBe(3);
    expect(explain(false, false)).toMatch(/any connected machine/i);
  });

  test("a shortfall that is not enforced is never given as a plain reason", () => {
    const machine: MachinePreview = {
      daemon_id: "d",
      name: "Attic",
      last_reported_at: null,
      eligible: false,
      considered: false,
      obstacles: [{ kind: "offline" }],
      unmet: ["os:macos (found linux)"],
      unreported: ["service:docker (not reported)"],
    };
    const common = ["this work may not go there", "offline"];

    expect(explainMachine(machine, { locations: false, capabilities: true })).toEqual([
      ...common,
      "does not meet os:macos (found linux)",
      "has no current report of service:docker (not reported)",
    ]);
    expect(explainMachine(machine, { locations: true, capabilities: false })).toEqual([
      ...common,
      "does not meet os:macos (found linux) (not enforced)",
      "has no current report of service:docker (not reported) (not enforced)",
    ]);
  });

  test("only an unanswered save leaves open whether it was saved", () => {
    const failed = (code: string, message: string) =>
      saveErrorMessage(new CommandResultError(message, { code, message }));

    expect(failed("ambiguous_transport", "timed out")).toMatch(/did not confirm/);
    expect(failed("unavailable", "error sending request")).toBe("Not saved. Sacrum could not be reached.");
    expect(failed("active_run", "workspace_locked")).toBe("Not saved. The ticket is running.");
    expect(failed("unknown_refusal", "forbidden")).toMatch(/^Not saved\. This account may not/);
    expect(failed("invalid_input", "invalid requirement: a name is missing")).toBe(
      "Not saved. invalid requirement: a name is missing"
    );
  });
});
