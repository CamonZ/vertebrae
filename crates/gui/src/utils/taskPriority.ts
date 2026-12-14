import type { Priority } from "../bindings";

export interface PriorityIndicator {
  glyph: string;
  color: string;
  label: string;
}

export function getPriorityIndicator(
  priority: Priority | null | undefined
): PriorityIndicator | null {
  switch (priority) {
    case "critical":
      return {
        glyph: "↑",
        color: "text-[var(--color-err)]",
        label: "Critical priority",
      };
    case "high":
      return {
        glyph: "↑",
        color: "text-[var(--color-warn)]",
        label: "High priority",
      };
    case "medium":
      return {
        glyph: "→",
        color: "text-[var(--color-fg-soft)]",
        label: "Medium priority",
      };
    case "low":
      return {
        glyph: "↓",
        color: "text-[var(--color-fg-mute)]",
        label: "Low priority",
      };
    default:
      return null;
  }
}

export interface PriorityMark extends PriorityIndicator {
  name: string;
}

const ATTENTION_PRIORITY_NAMES = {
  critical: "Critical",
  high: "High",
} as const;

export function attentionPriorityMark(
  priority: Priority | null | undefined
): PriorityMark | null {
  if (priority !== "critical" && priority !== "high") return null;

  const indicator = getPriorityIndicator(priority);

  return (
    indicator && { ...indicator, name: ATTENTION_PRIORITY_NAMES[priority] }
  );
}
