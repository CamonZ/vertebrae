export const EMPTY_FIELD_ERROR = "This field cannot be empty";

export interface CommitRules {
  value: string;
  allowEmpty: boolean;
  alwaysSave: boolean;
  validate?: ((value: string) => string | null) | undefined;
}

export type CommitDecision =
  | { kind: "save"; value: string }
  | { kind: "close" }
  | { kind: "reject"; error: string };

export type CommitTrigger = "submit" | "blur";

function abandonsOnBlur(trimmed: string, rules: CommitRules, trigger: CommitTrigger): boolean {
  return trigger === "blur" && trimmed === "" && (rules.alwaysSave || !rules.allowEmpty);
}

function rejection(trimmed: string, rules: CommitRules): string | null {
  if (!rules.allowEmpty && trimmed === "") return EMPTY_FIELD_ERROR;
  return rules.validate?.(trimmed) ?? null;
}

export function decideCommit(draft: string, rules: CommitRules, trigger: CommitTrigger = "submit"): CommitDecision {
  const trimmed = draft.trim();

  if (abandonsOnBlur(trimmed, rules, trigger)) return { kind: "close" };

  const error = rejection(trimmed, rules);
  if (error) return { kind: "reject", error };

  if (!rules.alwaysSave && trimmed === rules.value) return { kind: "close" };

  return { kind: "save", value: trimmed };
}
