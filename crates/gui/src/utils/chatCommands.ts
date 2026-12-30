export type ChatCommand = "clear" | "compact";

/** Only the exact command, with optional space around it, is not ordinary text. */
export const isClearCommand = (text: string) => text.trim() === "/clear";

/** The command `text` is in a chat with this harness; null sends it as a message. */
export function chatCommandOf(harness: string, text: string): ChatCommand | null {
  if (isClearCommand(text)) return "clear";
  return harness === "codex" && text.trim() === "/compact" ? "compact" : null;
}
