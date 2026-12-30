export { normalizeProjectPath, projectPathMatches } from "./localChatCatalog";
export {
  DEFAULT_LOCAL_CHAT_HARNESS,
  toIndexEntry,
  normalizeLocalChatSession,
  isDisposableClosedLocalChatSession,
  compareLocalChatSessionRecency,
  discussedChatIds,
  isDefaultEmptyLocalChatSession,
  summarizeLocalChatSession,
  hasLocalChatUserMessage,
  hasDurableLocalChatContent,
  isAutomaticLocalChatLabel,
  isUnsentDraftLabel,
  isPlaceholderLabel,
  unsentDraftLabel,
  type LocalChatSessionSummary,
} from "./localChatIndex";
