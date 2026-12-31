import type { Level, Priority } from "../../bindings";
import { taskLevelName } from "../shared/TaskLevelLabel";

export interface PropertyChoice<V> {
  value: V;
  label: string;
}

export const LEVEL_CHOICES: readonly PropertyChoice<Level>[] = (["epic", "ticket", "task"] as const).map((level) => ({
  value: level,
  label: taskLevelName(level),
}));

export const PRIORITY_CHOICES: readonly PropertyChoice<Priority | null>[] = [
  { value: null, label: "No priority" },
  { value: "critical", label: "Critical" },
  { value: "high", label: "High" },
  { value: "medium", label: "Medium" },
  { value: "low", label: "Low" },
];

export interface ChipPresentation {
  text: string;
  empty: boolean;
  action: string;
}

export function presentChip(name: string, valueLabel: string | null): ChipPresentation {
  const empty = valueLabel === null || valueLabel.trim() === "";

  return {
    text: empty ? name : valueLabel,
    empty,
    action: `${empty ? "Set" : "Change"} ${name.toLowerCase()}`,
  };
}

export function chipClassName(empty: boolean): string {
  const ink = empty ? "text-[var(--color-fg-mute)]" : "text-[var(--color-fg)]";
  return `inline-flex h-7 max-w-[18rem] cursor-pointer items-center gap-1.5 rounded-[var(--radius-md)] px-2 text-secondary transition-colors hover:bg-bg-hover aria-expanded:bg-bg-hover ${ink}`;
}

export function choiceLabel<V>(choices: readonly PropertyChoice<V>[], value: V): string | null {
  return choices.find((choice) => choice.value === value && choice.value !== null)?.label ?? null;
}

export function parseTags(input: string): string[] {
  const tags = input.split(",").map((tag) => tag.trim()).filter(Boolean);
  return [...new Set(tags)];
}

export function formatTags(tags: readonly string[]): string {
  return tags.join(", ");
}
