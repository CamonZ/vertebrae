import type { PickerEntry } from "./projectSwitcherModel";

export const PICKER_LIST_ID = "project-switcher-list";

export function pickerOptionId(entry: PickerEntry) {
  return entry.kind === "all"
    ? "project-switcher-all"
    : `project-switcher-option-${entry.project.slug}`;
}
