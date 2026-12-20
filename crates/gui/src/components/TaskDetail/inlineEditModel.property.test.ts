import { describe, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { decideCommit, EMPTY_FIELD_ERROR, type CommitDecision, type CommitRules, type CommitTrigger } from "./inlineEditModel";

const TEXTS = ["", "  ", "Ship it", " Ship it ", "bad", "Other"];

function referenceDecision(draft: string, rules: CommitRules, trigger: CommitTrigger): CommitDecision {
  const trimmed = draft.trim();
  const blank = trimmed.length === 0;
  const invalid = rules.validate?.(trimmed) ?? null;
  const required = !rules.allowEmpty;
  const leftBlank = trigger === "blur" && blank && (rules.alwaysSave || required);
  const unchanged = trimmed === rules.value && !rules.alwaysSave;

  const outcomes: [boolean, CommitDecision][] = [
    [leftBlank, { kind: "close" }],
    [blank && required, { kind: "reject", error: EMPTY_FIELD_ERROR }],
    [invalid !== null, { kind: "reject", error: String(invalid) }],
    [unchanged, { kind: "close" }],
  ];

  return outcomes.find(([applies]) => applies)?.[1] ?? { kind: "save", value: trimmed };
}

function drawCase(tc: hegel.TestCase) {
  const rejectsBad = tc.draw(gs.booleans());
  const rules: CommitRules = {
    value: tc.draw(gs.sampledFrom(["", "Ship it", "Other"])),
    allowEmpty: tc.draw(gs.booleans()),
    alwaysSave: tc.draw(gs.booleans()),
    validate: rejectsBad ? (value) => (value === "bad" ? "Not allowed" : null) : undefined,
  };

  return {
    draft: tc.draw(gs.sampledFrom(TEXTS)),
    rules,
    trigger: tc.draw(gs.sampledFrom(["submit", "blur"] as const)),
  };
}

describe("inline edit commits", () => {
  test("every commit matches the reference decision", () => {
    hegel.test((tc) => {
      const { draft, rules, trigger } = drawCase(tc);

      expect(decideCommit(draft, rules, trigger)).toEqual(referenceDecision(draft, rules, trigger));
    }, { testCases: 400 });
  });

  test("a saved value is always trimmed and never an unchanged value of an existing record", () => {
    hegel.test((tc) => {
      const { draft, rules, trigger } = drawCase(tc);
      const decision = decideCommit(draft, rules, trigger);

      if (decision.kind !== "save") return;
      expect(decision.value).toBe(decision.value.trim());
      if (!rules.alwaysSave) expect(decision.value).not.toBe(rules.value);
    }, { testCases: 400 });
  });

  test("leaving a field never raises an emptiness error, so a blank draft can always be abandoned", () => {
    hegel.test((tc) => {
      const { draft, rules } = drawCase(tc);

      expect(decideCommit(draft, rules, "blur")).not.toEqual({ kind: "reject", error: EMPTY_FIELD_ERROR });
    }, { testCases: 400 });
  });
});
