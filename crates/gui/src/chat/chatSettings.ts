import type { ChatSession } from "./chatSession";

const SETTING_KEYS = [
  "harness",
  "providerId",
  "selectedModelId",
  "selectedReasoningEffort",
  "selectedSpeedTier",
  "selectedPersonality",
  "permissionMode",
] as const;

export type ChatSettings = Pick<ChatSession, (typeof SETTING_KEYS)[number]>;

export function chatSettings(source: ChatSettings): ChatSettings {
  const chosen = SETTING_KEYS.filter((key) => source[key] !== undefined);

  return Object.fromEntries(chosen.map((key) => [key, source[key]])) as ChatSettings;
}
