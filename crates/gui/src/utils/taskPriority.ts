import type { Priority } from "../bindings";

export interface PriorityIndicator {
  glyph: string;
  color: string;
  label: string;
}

const PRIORITY_INDICATORS: Record<Priority, PriorityIndicator> = {
  critical: { glyph: "↑", color: "text-[var(--color-err)]", label: "Critical priority" },
  high: { glyph: "↑", color: "text-[var(--color-warn)]", label: "High priority" },
  medium: { glyph: "→", color: "text-[var(--color-fg-soft)]", label: "Medium priority" },
  low: { glyph: "↓", color: "text-[var(--color-fg-mute)]", label: "Low priority" },
};

export const getPriorityIndicator = (priority: Priority | null | undefined): PriorityIndicator | null =>
  priority ? PRIORITY_INDICATORS[priority] : null;

export interface PriorityMark extends PriorityIndicator {
  name: string;
}

const ATTENTION_PRIORITY_NAMES = { critical: "Critical", high: "High" } as const;

export function attentionPriorityMark(priority: Priority | null | undefined): PriorityMark | null {
  if (priority !== "critical" && priority !== "high") return null;
  return { ...PRIORITY_INDICATORS[priority], name: ATTENTION_PRIORITY_NAMES[priority] };
}
