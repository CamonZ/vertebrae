import type { Level } from "../../bindings";

export function taskLevelName(level: Level | null): string {
  switch (level) {
    case "epic":
      return "Epic";
    case "ticket":
      return "Ticket";
    case "task":
      return "Task";
    case null:
      return "—";
  }
}

export function levelTextColor(level: Level | null): string {
  switch (level) {
    case "epic":
      return "text-info";
    case "ticket":
      return "text-accent";
    case "task":
      return "text-fg-soft";
    default:
      return "text-fg-mute";
  }
}
