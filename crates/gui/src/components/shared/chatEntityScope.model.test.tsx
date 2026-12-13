import { QueryClientProvider } from "@tanstack/react-query";
import { act, cleanup, render, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { ProjectScope } from "../../bindings";
import { queryClient } from "../../query/queryClient";
import { useEntityPanelStore } from "../../stores/entityPanelStore";
import { usePanelFocusStore } from "../../stores/panelFocusStore";
import {
  resetProjectScopedStores,
  selectProjectScope,
} from "../../stores/projectScopedStores";
import { initializeProjectScope } from "../../stores/projectSelection";
import { ChatMessages } from "../ChatWindow/ChatMessages";
import { GlobalEntityPanelHost } from "../GlobalEntityPanelHost";
import {
  ADVERSARIAL_PREFIX,
  IDS,
  makeDocArtifact,
  makeFlowArtifact,
  pathToProjectId,
  SAVED_PROJECTS,
  SCOPE_B,
  type ScopeModelAction,
} from "./chatEntityScopeFixtures";

const mockedCommands = vi.hoisted(() => ({
  getProjects: vi.fn(),
  getLocalFileRoots: vi.fn(),
  listArtifactPresentations: vi.fn(),
  findArtifactPresentation: vi.fn(),
  listTaskArtifacts: vi.fn(),
}));

vi.mock("../../bindings", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../../bindings")>();
  return { ...actual, commands: { ...actual.commands, ...mockedCommands } };
});

vi.mock("./FlowSpecView", () => ({
  FlowSpecView: ({ source }: { source: string }) => (
    <span data-testid="flow-spec-stub">{source}</span>
  ),
}));

interface PendingRequest {
  projectId: string;
  settled: boolean;
  resolve: () => void;
}

function makeConversationTree(text: string, projectPath: string | null) {
  return (
    <QueryClientProvider client={queryClient}>
      <MemoryRouter initialEntries={["/chat"]}>
        <ChatMessages
          sessionId={`session-${projectPath ?? "none"}`}
          projectPath={projectPath}
          messages={[
            {
              kind: "assistant",
              text,
              timestamp: "2026-12-13T18:00:00Z",
            },
          ]}
          assistantLabel="Assistant"
          isEmpty={false}
          isActive={false}
          isWaiting={false}
          activityLabel={null}
          compactionSummary={null}
          streamingAssistant={null}
        />
        <GlobalEntityPanelHost />
      </MemoryRouter>
    </QueryClientProvider>
  );
}

function settleNext(queue: PendingRequest[], index: number) {
  if (queue.length === 0) return;
  const pending = queue.at(index % queue.length);
  if (pending && !pending.settled) {
    pending.settled = true;
    pending.resolve();
  }
}

function assertModelView(
  currentConversation: string | null,
  openedDetailScope: string | null,
  resolvedPresentations: ReadonlySet<string>,
  resolvedDetails: ReadonlySet<string>
) {
  const expectedProject = pathToProjectId(currentConversation);
  const flowStub = screen.queryByTestId("flow-spec-stub");

  if (expectedProject && resolvedPresentations.has(expectedProject)) {
    expect(flowStub).toHaveTextContent(`flow flow-${expectedProject}`);
  } else {
    expect(flowStub).toBeNull();
  }

  const inspector = screen.queryByTestId("artifact-inspector-panel");
  if (openedDetailScope === null) {
    expect(inspector).toBeNull();
    return;
  }

  if (openedDetailScope === "unavailable") {
    expect(inspector).not.toBeNull();
    if (inspector) {
      expect(
        within(inspector).getByText(
          "This conversation is not associated with an available project."
        )
      ).toBeInTheDocument();
    }
    return;
  }

  if (resolvedDetails.has(openedDetailScope)) {
    expect(inspector).not.toBeNull();
    if (inspector) {
      expect(
        within(inspector).getByRole("heading", {
          name: `detail-${openedDetailScope}`,
        })
      ).toBeInTheDocument();
    }
  } else if (inspector) {
    expect(within(inspector).queryByRole("heading")).toBeNull();
  }
}

function setupDeferredCommands(
  presentationQueue: PendingRequest[],
  detailQueue: PendingRequest[],
  resolvedPresentations: Set<string>,
  resolvedDetails: Set<string>
) {
  mockedCommands.getProjects.mockResolvedValue({ status: "ok", data: SAVED_PROJECTS });
  mockedCommands.getLocalFileRoots.mockResolvedValue({ status: "ok", data: [] });
  mockedCommands.listTaskArtifacts.mockResolvedValue({ status: "ok", data: [] });

  mockedCommands.listArtifactPresentations.mockImplementation(
    (scope: ProjectScope | null) =>
      new Promise((resolve) => {
        const projectId = scope?.project_id ?? "none";
        presentationQueue.push({
          projectId,
          settled: false,
          resolve: () => {
            resolvedPresentations.add(projectId);
            resolve({
              status: "ok",
              data: [makeFlowArtifact(IDS.flow, projectId, `flow-${projectId}`)],
            });
          },
        });
      })
  );

  mockedCommands.findArtifactPresentation.mockImplementation(
    (artifactId: string, scope: ProjectScope | null) =>
      new Promise((resolve) => {
        const projectId = scope?.project_id ?? "none";
        detailQueue.push({
          projectId,
          settled: false,
          resolve: () => {
            resolvedDetails.add(projectId);
            resolve({
              status: "ok",
              data: makeDocArtifact(
                artifactId,
                projectId,
                `${projectId}.md`,
                `detail-${projectId}`
              ),
            });
          },
        });
      })
  );
}

describe("chat Vertebrae entity link race isolation model", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    queryClient.clear();
    resetProjectScopedStores();
    useEntityPanelStore.getState().reset();
    usePanelFocusStore.getState().reset();
    initializeProjectScope(SCOPE_B);
  });

  afterEach(() => {
    cleanup();
    queryClient.clear();
    useEntityPanelStore.getState().reset();
    usePanelFocusStore.getState().reset();
  });

  it(
    "model: generated selected-project switches, conversation switches, and out-of-order responses never leak cross-scope data",
    () =>
      hegel.testAsync(
        async (tc) => {
          const actions = tc.draw(
            gs.arrays(
              gs.record({
                kind: gs.sampledFrom([
                  "selectProject",
                  "switchConversation",
                  "openArtifact",
                  "resolvePresentation",
                  "resolveDetail",
                ] as const),
                project: gs.sampledFrom(["proj-a", "proj-b", "proj-c"] as const),
                conversation: gs.sampledFrom([
                  "/repo/alpha",
                  "/repo/beta",
                  "/repo/gamma",
                  "/repo/unknown",
                  null,
                ] as const),
                requestIndex: gs.integers({ minValue: 0, maxValue: 16 }),
              }),
              { minSize: 1, maxSize: 18 }
            )
          );

          vi.clearAllMocks();
          queryClient.clear();
          resetProjectScopedStores();
          useEntityPanelStore.getState().reset();
          usePanelFocusStore.getState().reset();
          initializeProjectScope(SCOPE_B);

          const presentationQueue: PendingRequest[] = [];
          const detailQueue: PendingRequest[] = [];
          const resolvedPresentations = new Set<string>();
          const resolvedDetails = new Set<string>();
          setupDeferredCommands(
            presentationQueue,
            detailQueue,
            resolvedPresentations,
            resolvedDetails
          );

          const markdownText = `[Flow](vtb://artifact/${IDS.flow}) [Doc](vtb://artifact/${IDS.document})`;
          let currentConversation: string | null = "/repo/alpha";
          let openedDetailScope: string | null = null;

          vi.useFakeTimers();
          const ui = render(makeConversationTree(markdownText, currentConversation));
          const flush = async () => {
            await act(async () => {
              await vi.advanceTimersByTimeAsync(1);
            });
          };

          const applyStep = (step: ScopeModelAction) => {
            if (step.kind === "selectProject") {
              selectProjectScope({
                same_connection: true,
                scope: { connection_id: "conn-1", project_id: step.project },
              });
              openedDetailScope = null;
              return;
            }
            if (step.kind === "switchConversation") {
              currentConversation = step.conversation;
              ui.rerender(makeConversationTree(markdownText, currentConversation));
              return;
            }
            if (step.kind === "openArtifact") {
              screen.getByRole("link", { name: `Open artifact ${IDS.document}` }).click();
              openedDetailScope = pathToProjectId(currentConversation) ?? "unavailable";
              return;
            }
            if (step.kind === "resolvePresentation") {
              settleNext(presentationQueue, step.requestIndex);
              return;
            }
            settleNext(detailQueue, step.requestIndex);
          };

          try {
            await flush();
            for (const step of [...ADVERSARIAL_PREFIX, ...actions]) {
              act(() => {
                applyStep(step);
              });
              await flush();
              assertModelView(
                currentConversation,
                openedDetailScope,
                resolvedPresentations,
                resolvedDetails
              );
            }
          } finally {
            ui.unmount();
            queryClient.clear();
            vi.useRealTimers();
          }
        },
        { testCases: 40 }
      ),
    30_000
  );
});
