import type {
  CapabilityKind,
  Enforcement,
  MachinePreview,
  PlacementAlternative,
  PlacementPolicy,
  PreviewWarning,
  RequirementsDraft,
  RequirementsPreview,
} from "../../bindings";
import { daemonErrorKind, daemonActionErrorMessage, isAmbiguousDaemonError } from "../../daemons/errors";
import { errorMessage } from "../../query";
import { explainObstacle, resourceNames } from "../TaskDetail/placement";

/** Edits are lost on closing, and a save in flight must be waited for. */
export type EditPhase = "clean" | "edited" | "saving";

/** Keeps the system from rewriting names, versions and addresses. */
export const VERBATIM = { autoCorrect: "off", autoCapitalize: "none", spellCheck: false } as const;

export const policyOf = (draft: RequirementsDraft): PlacementPolicy =>
  draft.kind === "project" ? draft.policy : draft.additions;

export const withPolicy = (draft: RequirementsDraft, policy: PlacementPolicy): RequirementsDraft =>
  draft.kind === "project" ? { ...draft, policy } : { ...draft, additions: policy };

export const hasVersions = (kind: CapabilityKind) => kind === "tool" || kind === "service";

export const NEW_ALTERNATIVE: PlacementAlternative = {
  kind: "tool",
  name: "",
  minimum_version: null,
  below_version: null,
};

/** Switching to a kind without versions drops the versions, which Sacrum would refuse. */
export function withKind(alternative: PlacementAlternative, kind: CapabilityKind): PlacementAlternative {
  if (hasVersions(kind)) return { ...alternative, kind };
  return { ...alternative, kind, minimum_version: null, below_version: null };
}

export const ACCELERATOR = "accelerator:";

export const isNamed = (name: string) => name.trim() !== "";
export const isNamedResource = (name: string) => name.replace(ACCELERATOR, "").trim() !== "";
export const isAmount = (amount: number) => Number.isSafeInteger(amount) && amount > 0;

/** What is still missing in a form, before Sacrum's own rules are checked. */
export function gapIn(policy: PlacementPolicy): string | null {
  const names = policy.requirements.flatMap(({ any_of }) => any_of.map(({ name }) => name));
  if (!names.every(isNamed) || !policy.resources.every(({ name }) => isNamedResource(name))) {
    return "Fill in the empty names, or remove their rows.";
  }
  if (!policy.resources.every(({ amount }) => isAmount(amount))) {
    return "Each amount must be a whole number above zero.";
  }
  return null;
}

export function explainEnforcement({ locations, capabilities }: Enforcement): string {
  if (capabilities) return "Only allowed locations with a usable checkout that meet the requirements";
  if (locations) return "Only allowed locations with a usable checkout; requirements are ignored";
  return "Any connected machine, even where you did not allow the project";
}

export function hasChanges({ enforcement_before, enforcement, added, removed }: RequirementsPreview): boolean {
  return (
    enforcement_before.locations !== enforcement.locations ||
    enforcement_before.capabilities !== enforcement.capabilities ||
    added.length > 0 ||
    removed.length > 0
  );
}

const needs = (lines: readonly string[]) => lines.join(", ");

/** Why a machine is not eligible, and what would be lacking if it were enforced. */
export function explainMachine(machine: MachinePreview, enforcement: Enforcement): string[] {
  const shortfalls = [
    machine.unmet.length > 0 && `does not meet ${needs(machine.unmet)}`,
    machine.unreported.length > 0 && `has no current report of ${needs(machine.unreported)}`,
  ].filter((each) => each !== false);

  const reasons = [
    ...(machine.considered ? [] : ["this work may not go there"]),
    ...machine.obstacles.map(explainObstacle),
  ];
  if (enforcement.capabilities) return [...reasons, ...shortfalls];
  return [...reasons, ...shortfalls.map((shortfall) => `${shortfall} (not enforced)`)];
}

export function explainWarning(warning: PreviewWarning): string {
  switch (warning.kind) {
    case "not_enforced":
      return "Sacrum ignores these requirements until the project enforces them.";
    case "no_eligible_machine":
      return "No machine is eligible, so new work waits until one is.";
    case "partial_reports":
      return `${needs(warning.machines)} reported only part of what is required. What is not reported counts as missing.`;
    case "resources_not_compared":
      return `Free ${resourceNames(warning.resources)} is not compared here. Sacrum does that when it places a ticket.`;
  }
}

export function saveErrorMessage(error: Error): string {
  const kind = daemonErrorKind(error);
  const message = errorMessage(error);
  if (isAmbiguousDaemonError(kind)) {
    return "Sacrum did not confirm this change. The comparison above is up to date; check it before saving again.";
  }
  if (kind === "unavailable") return "Not saved. Sacrum could not be reached.";
  if (kind === "active_run") return "Not saved. The ticket is running.";
  if (kind === "not_found" || /unauthori[sz]ed|forbidden|permission|access denied/i.test(message)) {
    return "Not saved. This account may not change it, or it no longer exists.";
  }
  return `Not saved. ${daemonActionErrorMessage(kind, message)}`;
}
