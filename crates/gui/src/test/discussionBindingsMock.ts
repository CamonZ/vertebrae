import { vi } from "vitest";

export function discussionBindingsMock() {
  const listener = () => ({
    listen: vi.fn(() => Promise.resolve(() => {})),
  });

  return {
    commands: {
      getSupportedLocalChatHarnesses: vi.fn(),
      createLocalChatSession: vi.fn(),
      sendLocalChatMessage: vi.fn(() =>
        Promise.resolve({ status: "ok", data: null })
      ),
      interruptLocalChatTurn: vi.fn(() =>
        Promise.resolve({ status: "ok", data: null })
      ),
      closeLocalChatSession: vi.fn(() => Promise.resolve({ status: "ok" })),
      checkReviewAnchorWorktree: vi.fn(),
      captureReviewAnchor: vi.fn(),
      mapReviewThreads: vi.fn(() =>
        Promise.resolve({ status: "ok", data: [] })
      ),
      listReviewThreads: vi.fn(() =>
        Promise.resolve({ status: "ok", data: [] })
      ),
      putReviewThread: vi.fn(() =>
        Promise.resolve({ status: "ok", data: null })
      ),
      readReviewAnchor: vi.fn(() =>
        Promise.resolve({ status: "ok", data: "" })
      ),
      loadLocalChatSessionIndex: vi.fn(() =>
        Promise.resolve({ status: "ok", data: [] })
      ),
      getProjects: vi.fn(() => Promise.resolve({ status: "ok", data: [] })),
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
