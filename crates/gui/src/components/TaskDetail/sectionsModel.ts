import type { Section, SectionType } from "../../bindings";

export type SectionShape = "text" | "list" | "checklist";

export interface SectionKind {
  type: SectionType;
  label: string;
  noun: string;
  shape: SectionShape;
}

export const SECTION_KINDS: readonly SectionKind[] = [
  { type: "goal", label: "Goal", noun: "goal", shape: "text" },
  { type: "context", label: "Context", noun: "context", shape: "text" },
  { type: "current_behavior", label: "Current behavior", noun: "current behavior", shape: "text" },
  { type: "desired_behavior", label: "Desired behavior", noun: "desired behavior", shape: "text" },
  { type: "checklist_item", label: "Checklist", noun: "checklist item", shape: "checklist" },
  { type: "testing_criterion", label: "Testing criteria", noun: "testing criterion", shape: "checklist" },
  { type: "constraint", label: "Constraints", noun: "constraint", shape: "list" },
  { type: "anti_pattern", label: "Anti-patterns", noun: "anti-pattern", shape: "list" },
  { type: "failure_test", label: "Failure tests", noun: "failure test", shape: "list" },
];

export type SectionsByType = ReadonlyMap<SectionType, readonly Section[]>;

const byOrder = (a: Section, b: Section) => (a.order ?? 0) - (b.order ?? 0);

export function groupSections(sections: readonly Section[]): SectionsByType {
  const grouped = new Map<SectionType, Section[]>();

  for (const section of sections) {
    const list = grouped.get(section.type) ?? [];
    list.push(section);
    grouped.set(section.type, list);
  }

  for (const list of grouped.values()) list.sort(byOrder);
  return grouped;
}

export function absentKinds(grouped: SectionsByType): SectionKind[] {
  return SECTION_KINDS.filter((kind) => (grouped.get(kind.type)?.length ?? 0) === 0);
}

export type MoveDirection = -1 | 1;

export function swapTarget(
  items: readonly Section[],
  index: number,
  direction: MoveDirection
): [number, number] | null {
  const current = items.at(index);
  const neighbour = index + direction >= 0 ? items.at(index + direction) : undefined;
  if (index < 0 || current?.order == null || neighbour?.order == null) return null;

  return [current.order, neighbour.order];
}

export type CriterionStatus = "met" | "not_met" | "pending";

export function criterionStatus(section: Section): CriterionStatus {
  if (section.done === true) return "met";
  if (section.done === false && section.done_at != null) return "not_met";
  return "pending";
}
