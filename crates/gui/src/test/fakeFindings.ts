import type { FindingInput, FindingPlacement, FindingStatus, PlacedFinding } from "../bindings";

/** What its source keyed `key`, in `path` unless it is about the whole change. */
export function finding(
  key: string,
  placement: FindingPlacement,
  { path = "a.rs", source = "code review", status = { kind: "open" }, ...reported }: Partial<FindingInput> & { path?: string; source?: string; status?: FindingStatus } = {}
): PlacedFinding {
  return {
    finding: {
      id: `finding-${key}`,
      source,
      run: null,
      revision_id: "rev-1",
      reported_at: "",
      reported: { key, kind: "behaviour", severity: "medium", title: `Title ${key}`, problem: `Problem ${key}`, ...reported },
      anchor: placement.kind === "whole_change" ? null : { path, line: 1, code: "one", chunk: null },
      status,
    },
    placement,
  };
}

/** A finding once a person dismissed it, for the reason given, or reopened it. */
export function changed(placed: PlacedFinding, { finding_id, reason }: Record<string, unknown>): PlacedFinding {
  if (placed.finding.id !== finding_id) return placed;
  const status: FindingStatus = typeof reason === "string" ? { kind: "dismissed", by: "you", reason } : { kind: "open" };
  return { ...placed, finding: { ...placed.finding, status } };
}
