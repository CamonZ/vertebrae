import type { ChatSession } from "../../chat/chatSession";
import { useChatStore } from "../../stores/chatStore";
import type { DiscussionModelChoice } from "../../utils/inlineDiscussionModel";

export type ReadyModelChoice = Extract<DiscussionModelChoice, { error: null }>;

export const runsOn = (
  session: Pick<ChatSession, "harness" | "providerId">,
  choice: ReadyModelChoice
) =>
  session.harness === choice.harness &&
  (session.providerId ?? null) === choice.providerId;

export function applyModel(
  sessionId: string,
  choice: Pick<ReadyModelChoice, "modelId" | "reasoningEffort" | "speedTier" | "personality">
) {
  const store = useChatStore.getState();
  store.setSessionSelectedModel(sessionId, choice.modelId);
  store.setSessionReasoningEffort(sessionId, choice.reasoningEffort);
  store.setSessionSpeedTier(sessionId, choice.speedTier);
  store.setSessionPersonality(sessionId, choice.personality);
}
