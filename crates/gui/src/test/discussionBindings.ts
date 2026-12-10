import { vi } from "vitest";

const listener = () => ({
  listen: vi.fn(() => Promise.resolve(() => {})),
});

export function discussionBindings() {
  return {
    commands: {
      getSupportedLocalChatHarnesses: vi.fn(),
      createLocalChatSession: vi.fn(),
      sendLocalChatMessage: vi.fn(),
      interruptLocalChatTurn: vi.fn(),
      closeLocalChatSession: vi.fn(),
      deleteLocalChatAnnotations: vi.fn(),
      checkReviewAnchorWorktree: vi.fn(),
      captureReviewAnchor: vi.fn(),
      mapReviewThreads: vi.fn(),
      listReviewThreads: vi.fn(),
      putReviewThread: vi.fn(),
      tombstoneReviewThread: vi.fn(),
      readReviewAnchor: vi.fn(),
      loadLocalChatSessionIndex: vi.fn(),
      getProjects: vi.fn(),
    },
    events: {
      localChatTextEvent: listener(),
      localChatSessionEndEvent: listener(),
      localChatSessionErrorEvent: listener(),
      localChatToolCallEvent: listener(),
      localChatToolResultEvent: listener(),
      localChatSessionInitEvent: listener(),
      localChatTurnStartedEvent: listener(),
      localChatSessionTitleEvent: listener(),
      localChatSessionUsageEvent: listener(),
      localChatFileChangeEvent: listener(),
      permissionRequestEvent: listener(),
      localChatSessionWarningEvent: listener(),
      localChatCompactionEvent: listener(),
      localChatAnnotationEvent: listener(),
      reviewThreadChanged: listener(),
      reviewThreadCatalogRecovered: listener(),
    },
  };
}
