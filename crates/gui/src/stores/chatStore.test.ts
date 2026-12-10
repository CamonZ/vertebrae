import { EMPTY_WORKSPACE } from "./chatWorkspace";
import { materializeLiveAssistantMessages } from "./liveAssistantMessages";
import { describe, it, expect, beforeEach, afterEach, vi } from "vitest";
import { doStartSession } from "../hooks/useLocalChat";
import { usePendingCommentsStore } from "./pendingCommentsStore";
import { chatFocusArea, saveChatFocusArea } from "./chatViewMemory";
import { useChatSideColumnStore } from "./chatSideColumnStore";
import { useChatStore, type ChatMessage } from "./chatStore";
import {
  clearPersistedLocalChatSessions,
  findPersistedDefaultEmptyLocalChatSession,
  isLocalChatSessionCleared,
  loadPersistedLocalChatSession,
  persistLocalChatSession,
} from "../utils/localChatPersistence";
import { commands } from "../bindings";
import * as persistence from "../utils/localChatPersistence";
import { routeLocalChatTextEvent } from "../hooks/useLocalChatEventRouter";
import { doRegenerateSessionTitle } from "../hooks/useLocalChat";
import { associationDriverSessionIds } from "../utils/chatAssociation/driverSessions";

describe("chatStore", () => {
  beforeEach(() => {
    vi.spyOn(commands, "discoverLocalChatChildSessions").mockResolvedValue({
      status: "ok",
      data: [],
    });
    vi.spyOn(commands, "deleteLocalChatAnnotations").mockResolvedValue({
      status: "ok",
      data: null,
    });
    localStorage.clear();
    clearPersistedLocalChatSessions();
    useChatSideColumnStore.getState().forget();
    // Reset store to initial state
    useChatStore.setState({
      sessions: {},
      activeSessionId: null,
      paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
      panelOpen: false,
      localSessionSummaries: {},
      spawnOutlineRevisions: {},
      spawnOutlineSignatures: {},
    });
  });

  afterEach(() => {
    vi.restoreAllMocks();
    vi.useRealTimers();
  });

  describe("history recovery", () => {
    const line = (n: number) =>
      JSON.stringify({
        version: 1,
        event_id: `history-${n}`,
        stream_id: "history",
        sequence: n,
        correlation: { session_id: "history", thread_id: "history" },
        timestamp: `2026-01-01T00:00:0${n}Z`,
        semantics: "snapshot",
        type: "turn_input",
        data: {
          thread_id: "history",
          content: `message ${n}`,
          provenance: "human",
        },
      });
    const page = (
      events: number[],
      key = "revision",
      cursor: string | null = null
    ) => ({
      status: "ok" as const,
      data: {
        events: events.map(line),
        cache_key: key,
        next_cursor: cursor,
        has_more: cursor !== null,
      },
    });
    const seed = () => {
      const id = useChatStore
        .getState()
        .openSession("History", "/repo/history");
      const message: ChatMessage = {
        kind: "user",
        text: "message 2",
        timestamp: "2026-01-01T00:00:02Z",
      };
      useChatStore.setState((state) => ({
        sessions: {
          ...state.sessions,
          [id]: {
            ...state.sessions[id],
            providerResumeId: "history",
            selectedSpeedTier: "default",
            messages: [message],
            providerReplay: {
              generation: 12345,
              lines: [line(2)],
              cacheKey: "revision",
              nextCursor: "old-cursor",
              hasMore: true,
              loading: null,
              loaded: true,
              error: null,
              installedMessages: [message],
              seenCursors: ["old-cursor"],
            },
          },
        },
      }));
      return id;
    };

    it("Retry history retries the failed older page with an unchanged cache key", async () => {
      const id = seed();
      const load = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce({
          status: "error",
          error: { message: "disk temporarily unavailable" },
        })
        .mockResolvedValueOnce(page([1]));
      expect(await useChatStore.getState().loadOlderReplayMessages(id)).toBe(
        false
      );
      expect(useChatStore.getState().sessions[id].providerReplay?.error).toBe(
        "disk temporarily unavailable"
      );
      useChatStore.getState().refreshProviderThreadSession(id);
      await vi.waitFor(() =>
        expect(
          useChatStore.getState().sessions[id].providerReplay?.hasMore
        ).toBe(false)
      );
      expect(load.mock.calls.map(([input]) => input.cursor)).toEqual([
        "old-cursor",
        "old-cursor",
      ]);
      expect(
        useChatStore.getState().sessions[id].providerReplay?.error
      ).toBeNull();
      expect(
        useChatStore
          .getState()
          .sessions[id].messages.map((m) => m.kind === "user" && m.text)
      ).toEqual(["message 1", "message 2"]);
    });

    it.each([
      "transcript replay cursor no longer matches the transcript revision",
      "transcript replay cursor is outside the retained event window",
    ])("rebases a failed cursor and keeps live messages: %s", async (error) => {
      const id = seed();
      const live: ChatMessage = {
        kind: "user",
        text: "live message",
        timestamp: "2026-01-01T00:00:04Z",
      };
      const load = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce({ status: "error", error: { message: error } })
        .mockImplementationOnce(async () => {
          // This live message is already present in the fresh transcript page.
          useChatStore.getState().addMessage(id, {
            kind: "user",
            text: "message 3",
            timestamp: "2026-01-01T00:00:03Z",
          });
          useChatStore.getState().addMessage(id, live);
          return page([2, 3], "new-revision", "new-cursor");
        })
        .mockResolvedValueOnce(page([1], "new-revision"));
      expect(await useChatStore.getState().loadOlderReplayMessages(id)).toBe(
        true
      );
      expect(load.mock.calls.map(([input]) => input.cursor)).toEqual([
        "old-cursor",
        null,
        "new-cursor",
      ]);
      expect(
        useChatStore
          .getState()
          .sessions[id].messages.map((m) => m.kind === "user" && m.text)
      ).toEqual(["message 1", "message 2", "message 3", "live message"]);
      expect(useChatStore.getState().sessions[id].providerReplay).toMatchObject(
        { cacheKey: "new-revision", error: null, hasMore: false }
      );
    });

    it("bounds recovery and reports the current failure without dropping visible history", async () => {
      const id = seed();
      const before = useChatStore.getState().sessions[id].messages;
      const load = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce({
          status: "error",
          error: {
            message:
              "transcript replay cursor no longer matches the transcript revision",
          },
        })
        .mockResolvedValueOnce(page([2], "new-revision", "new-cursor"))
        .mockResolvedValueOnce({
          status: "error",
          error: { message: "transcript changed again" },
        });
      expect(await useChatStore.getState().loadOlderReplayMessages(id)).toBe(
        false
      );
      expect(load).toHaveBeenCalledTimes(3);
      expect(useChatStore.getState().sessions[id].messages).toBe(before);
      expect(useChatStore.getState().sessions[id].providerReplay).toMatchObject(
        { error: "transcript changed again", loading: null }
      );
    });

    it("ignores a recovery result after the session is closed", async () => {
      const id = seed();
      vi.spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce({
          status: "error",
          error: {
            message:
              "transcript replay cursor no longer matches the transcript revision",
          },
        })
        .mockImplementationOnce(async () => {
          useChatStore.getState().closeSession(id);
          return page([1, 2]);
        });
      expect(await useChatStore.getState().loadOlderReplayMessages(id)).toBe(
        false
      );
      expect(useChatStore.getState().sessions[id]).toBeUndefined();
    });
  });

  it("preserves live gate details on catalog refresh but accepts a new execution", async () => {
    const id = useChatStore.getState().openSession("Gate chat");
    const gate = {
      task_run_id: "run",
      step_name: "approve",
      execution_id: "execution",
      artifact: "approval",
      draftable: true,
      fields: [
        {
          name: "approved",
          question: "Approve?",
          required: true,
          type: "boolean",
          value_type: "boolean",
          choices: null,
          multiple: false,
          format: null,
        },
      ],
    };
    const existing = { ...useChatStore.getState().sessions[id], gate };
    useChatStore.setState({ sessions: { [id]: existing } });
    const refresh = vi.spyOn(persistence, "refreshLocalChatSessionIndex");
    const persistedGate = {
      task_run_id: "run",
      step_name: "approve",
      execution_id: "execution",
      artifact: "approval",
    };
    refresh.mockResolvedValue({ [id]: { ...existing, gate: persistedGate } });

    await useChatStore.getState().refreshLocalSessionIndex(() => true);

    expect(useChatStore.getState().sessions[id].gate).toBe(gate);

    const replacement = { ...persistedGate, execution_id: "new-execution" };
    refresh.mockResolvedValue({ [id]: { ...existing, gate: replacement } });
    await useChatStore.getState().refreshLocalSessionIndex(() => true);

    expect(useChatStore.getState().sessions[id].gate).toBe(replacement);
  });

  it("applies a CDC entry to metadata without replacing live transcript or runtime state", () => {
    const id = useChatStore.getState().openSession("Live chat");
    const live = {
      ...useChatStore.getState().sessions[id],
      messages: [{ kind: "user", text: "local transcript" }] as ChatMessage[],
      backendSessionId: "runtime",
      lifecycle: "streaming" as const,
    };
    useChatStore.setState({ sessions: { [id]: live } });
    const apply = vi.spyOn(persistence, "applyRemoteLocalChatSession");
    apply.mockReturnValue({
      ...live,
      title: "Remote title",
      titleStatus: "manual",
      messages: [],
      backendSessionId: null,
      lifecycle: "idle",
      hasUserMessage: true,
    });

    useChatStore.getState().applyCatalogEntry(id, { id });

    const session = useChatStore.getState().sessions[id];
    expect(session.title).toBe("Remote title");
    expect(session.messages).toBe(live.messages);
    expect(session.backendSessionId).toBe("runtime");
    expect(session.lifecycle).toBe("streaming");
    expect(useChatStore.getState().localSessionSummaries[id]?.title).toBe(
      "Remote title"
    );

    // A remote tombstone never removes a chat with a live runtime.
    apply.mockReturnValue(null);
    useChatStore.getState().applyCatalogEntry(id, null);
    expect(useChatStore.getState().sessions[id]).toBeDefined();
    expect(useChatStore.getState().localSessionSummaries[id]).toBeUndefined();

    // Skipped entries (pending local intent) leave state untouched.
    apply.mockReturnValue(undefined);
    const before = useChatStore.getState();
    useChatStore.getState().applyCatalogEntry(id, { id });
    expect(useChatStore.getState().sessions).toBe(before.sessions);
  });

  describe("openSession", () => {
    it("creates a new neutral local chat session", () => {
      const id = useChatStore.getState().openSession("My Task");

      expect(id).toBeTruthy();
      const session = useChatStore.getState().sessions[id];
      expect(session).toBeDefined();
      expect(session.label).toBe("My Task");
      expect("scope" in session).toBe(false);
      expect("entityId" in session).toBe(false);
      expect(session.messages).toEqual([]);
      expect(session.status).toBe("open");
      expect(session.backendSessionId).toBeNull();
      expect(session.lifecycle).toBe("idle");
      expect(session.streamingAssistant).toBeNull();
      expect(session.title).toBeNull();
      expect(session.titleStatus).toBe("pending");
      expect(session.titleConfidence).toBeNull();
      expect(session.titleUserMessageCount).toBe(0);
    });

    it("sets the new session as active and opens the panel", () => {
      const id = useChatStore.getState().openSession("Workflow 1");

      expect(useChatStore.getState().activeSessionId).toBe(id);
      expect(useChatStore.getState().panelOpen).toBe(true);
    });

    it("reuses an existing session for the same project path", () => {
      const id1 = useChatStore.getState().openSession("Task A", "/repo/root");
      const id2 = useChatStore
        .getState()
        .openSession("Replacement Label", "/repo/root");

      expect(id1).toBe(id2);
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(1);
    });

    it("reuses the newest open session for the same project path", () => {
      useChatStore.setState({
        sessions: {
          older: {
            id: "older",
            label: "Older",
            messages: [],
            status: "open",
            harness: "claude",
            backendSessionId: null,
            providerResumeId: "conv-older",
            projectPath: "/repo/root",
            createdAt: "2026-01-01T00:00:00Z",
            updatedAt: "2026-01-01T00:00:00Z",
          },
          newer: {
            id: "newer",
            label: "Newer",
            messages: [],
            status: "open",
            harness: "claude",
            backendSessionId: null,
            providerResumeId: "conv-newer",
            projectPath: "/repo/root",
            createdAt: "2026-01-02T00:00:00Z",
            updatedAt: "2026-01-02T00:00:00Z",
          },
        },
        activeSessionId: null,
        panelOpen: false,
      });

      const reopened = useChatStore
        .getState()
        .openSession("New Chat", "/repo/root");

      expect(reopened).toBe("newer");
      expect(useChatStore.getState().activeSessionId).toBe("newer");
    });

    it("reusing session sets it as active and opens panel", () => {
      const id1 = useChatStore.getState().openSession("T1");
      useChatStore.getState().openSession("T2");

      // Close panel manually
      useChatStore.getState().setPanelOpen(false);
      expect(useChatStore.getState().panelOpen).toBe(false);

      // Reopen same session
      useChatStore.getState().openSession("T1");
      expect(useChatStore.getState().activeSessionId).toBe(id1);
      expect(useChatStore.getState().panelOpen).toBe(true);
    });

    it("creates separate sessions for different project paths", () => {
      const id1 = useChatStore.getState().openSession("Task 1", "/repo-a");
      const id2 = useChatStore.getState().openSession("Task 2", "/repo-b");

      expect(id1).not.toBe(id2);
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(2);
    });

    it("persists sessions without scope or entity fields", () => {
      const id = useChatStore.getState().openSession("New Chat");

      const session = useChatStore.getState().sessions[id];
      const persisted = loadPersistedLocalChatSession(id);
      expect("scope" in session).toBe(false);
      expect("entityId" in session).toBe(false);
      expect(persisted && "scope" in persisted).toBe(false);
      expect(persisted && "entityId" in persisted).toBe(false);
    });

    it("stores the project path captured when the session is opened", () => {
      const id = useChatStore.getState().openSession("New Chat", "/repo/root");

      expect(useChatStore.getState().sessions[id].projectPath).toBe(
        "/repo/root"
      );
    });

    it.each(["fast", "default"])(
      "hydrates a persisted session with %s tier for the same project path",
      (tier) => {
        const id = useChatStore
          .getState()
          .openSession("Task One", "/repo/root");
        useChatStore.getState().addMessage(id, {
          kind: "user",
          text: "remember this",
          timestamp: "2026-01-01T00:00:00Z",
        });
        useChatStore.getState().setBackendSessionId(id, "backend-1");
        useChatStore.getState().setProviderResumeId(id, "conv-1");
        useChatStore.getState().setSessionSelectedModel(id, "opus");
        useChatStore.getState().setSessionReasoningEffort(id, "high");
        useChatStore.getState().setSessionSpeedTier(id, tier);
        useChatStore
          .getState()
          .setSessionUsage(id, "claude-sonnet-4", { used: 50, max: 200000 });

        useChatStore.setState({
          sessions: {},
          activeSessionId: null,
          panelOpen: false,
        });

        const reopened = useChatStore
          .getState()
          .openSession("Replacement Label", "/repo/root");

        expect(reopened).toBe(id);
        expect(useChatStore.getState().activeSessionId).toBe(id);
        expect(useChatStore.getState().panelOpen).toBe(true);
        expect(useChatStore.getState().sessions[id]).toMatchObject({
          label: "Task One",
          projectPath: "/repo/root",
          backendSessionId: null,
          providerResumeId: "conv-1",
          selectedModelId: "opus",
          selectedReasoningEffort: "high",
          selectedSpeedTier: tier,
          model: "claude-sonnet-4",
          tokenUsage: { used: 50, max: 200000 },
        });
        expect(useChatStore.getState().sessions[id].messages).toEqual([]);
      }
    );

    it.each([
      ["fast", undefined],
      ["default", undefined],
      ["fast", null],
      ["default", null],
    ] as const)(
      "recovers %s from older metadata with local selection %s and sends it on resume",
      async (tier, localTier) => {
        const id = useChatStore
          .getState()
          .openSession("Recover tier", "/repo/tier");
        useChatStore.getState().setProviderResumeId(id, "tier-thread");
        if (localTier === null)
          useChatStore.getState().setSessionSpeedTier(id, null);
        useChatStore.setState({ sessions: {}, activeSessionId: null });
        const event = JSON.stringify({
          version: 1,
          event_id: "tier-event",
          stream_id: "replay",
          sequence: 1,
          correlation: { session_id: "tier-thread" },
          timestamp: "2026-01-01T00:00:00Z",
          semantics: "snapshot",
          type: "session_started",
          data: {
            provider: "openai",
            provider_resume_id: "tier-thread",
            model: "gpt-test",
            speed_tier_status: { requested: tier, active: null },
            tools: [],
          },
        });
        const replay = vi
          .spyOn(commands, "loadLocalChatSessionReplay")
          .mockResolvedValueOnce({
            status: "ok",
            data: {
              events: [JSON.stringify({ type: "future_event" })],
              cache_key: "tier-revision",
              next_cursor: "tier-older",
              has_more: true,
            },
          })
          .mockResolvedValueOnce({
            status: "ok",
            data: {
              events: [event],
              cache_key: "tier-revision",
              next_cursor: null,
              has_more: false,
            },
          });
        useChatStore.getState().openSession("Recover tier", "/repo/tier");
        await vi.waitFor(() =>
          expect(useChatStore.getState().sessions[id].selectedSpeedTier).toBe(
            tier
          )
        );
        expect(replay).toHaveBeenCalledTimes(2);
        expect(
          useChatStore.getState().sessions[id].providerReplay?.nextCursor
        ).toBe("tier-older");
        expect(loadPersistedLocalChatSession(id)?.selectedSpeedTier).toBe(tier);
        const create = vi
          .spyOn(commands, "createLocalChatSession")
          .mockResolvedValue({ status: "ok", data: null });
        await doStartSession(useChatStore.getState().sessions[id], id, {
          setBackendSessionId: vi.fn(),
          addMessage: vi.fn(),
          setSessionLifecycle: vi.fn(),
        });
        expect(create).toHaveBeenCalledWith(
          expect.objectContaining({
            provider_resume_id: "tier-thread",
            speed_tier: tier,
          })
        );
      }
    );

    it("keeps a user selection made while provider recovery is pending", async () => {
      const id = useChatStore
        .getState()
        .openSession("Tier race", "/repo/tier-race");
      useChatStore.getState().setProviderResumeId(id, "race-thread");
      useChatStore.setState({ sessions: {}, activeSessionId: null });
      let resolve!: (
        value: Awaited<ReturnType<typeof commands.loadLocalChatSessionReplay>>
      ) => void;
      vi.spyOn(commands, "loadLocalChatSessionReplay").mockImplementation(
        () =>
          new Promise((done) => {
            resolve = done;
          })
      );
      useChatStore.getState().openSession("Tier race", "/repo/tier-race");
      useChatStore.getState().setSessionSpeedTier(id, "default");
      resolve({
        status: "ok",
        data: {
          events: [
            JSON.stringify({
              version: 1,
              type: "session_started",
              data: {
                provider_resume_id: "race-thread",
                speed_tier_status: { requested: "fast" },
              },
            }),
          ],
          cache_key: "race",
          next_cursor: null,
          has_more: false,
        },
      });
      await vi.waitFor(() =>
        expect(
          useChatStore.getState().sessions[id].providerReplay?.loaded
        ).toBe(true)
      );
      expect(useChatStore.getState().sessions[id].selectedSpeedTier).toBe(
        "default"
      );
    });

    it("replays normalized provider events when reopening a persisted session", async () => {
      const id = useChatStore
        .getState()
        .openSession("Task Replay", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-replay");
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      const replay = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValue({
          status: "ok",
          data: {
            events: [
              JSON.stringify({
                version: 1,
                event_id: "event-1",
                stream_id: "local-replay/session",
                sequence: 1,
                correlation: { session_id: "conv-replay" },
                timestamp: "2026-01-01T00:00:00Z",
                semantics: "snapshot",
                type: "session_started",
                data: {
                  provider: "anthropic",
                  model: "sonnet",
                  provider_resume_id: "conv-replay",
                  tools: [],
                },
              }),
              JSON.stringify({
                version: 1,
                event_id: "event-2",
                stream_id: "local-replay/session",
                sequence: 2,
                correlation: {
                  session_id: "conv-replay",
                  thread_id: "conv-replay",
                },
                timestamp: "2026-01-01T00:00:01Z",
                semantics: "snapshot",
                type: "turn_input",
                data: {
                  thread_id: "conv-replay",
                  content: "remember this",
                  provenance: "human",
                },
              }),
              JSON.stringify({
                version: 1,
                event_id: "event-3",
                stream_id: "local-replay/session",
                sequence: 3,
                correlation: {
                  session_id: "conv-replay",
                  thread_id: "conv-replay",
                },
                timestamp: "2026-01-01T00:00:02Z",
                semantics: "snapshot",
                type: "text",
                data: { text: "welcome back" },
              }),
            ],
            cache_key: "revision-1",
            next_cursor: null,
            has_more: false,
          },
        });

      const reopened = useChatStore
        .getState()
        .openSession("Replacement Label", "/repo/root");
      expect(reopened).toBe(id);
      await new Promise((resolve) => setTimeout(resolve, 0));

      expect(replay).toHaveBeenCalledWith({
        session_id: id,
        harness: "claude",
        provider_resume_id: "conv-replay",
        project_path: "/repo/root",
        created_at: expect.any(String),
        cursor: null,
        limit: 200,
      });
      expect(useChatStore.getState().sessions[id].messages).toEqual([
        {
          kind: "session_start",
          model: "sonnet",
          timestamp: "2026-01-01T00:00:00Z",
        },
        {
          kind: "user",
          text: "remember this",
          timestamp: "2026-01-01T00:00:01Z",
        },
        {
          kind: "assistant",
          text: "welcome back",
          timestamp: "2026-01-01T00:00:02Z",
        },
      ]);
      expect(useChatStore.getState().sessions[id].providerReplay).toEqual({
        generation: expect.any(Number),
        lines: expect.any(Array),
        cacheKey: "revision-1",
        nextCursor: null,
        hasMore: false,
        loading: null,
        loaded: true,
        error: null,
        installedMessages: expect.any(Array),
        seenCursors: [],
      });
      expect(
        useChatStore.getState().sessions[id].providerReplay?.installedMessages
      ).toHaveLength(3);
    });

    it("shows the newest page first and preserves it when older history fails", async () => {
      const id = useChatStore
        .getState()
        .openSession("Incomplete Replay", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-incomplete");
      // Known settings keep transcript pagination lazy.
      useChatStore.getState().setSessionSpeedTier(id, "default");
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      const replay = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce({
          status: "ok",
          data: {
            events: [
              JSON.stringify({
                version: 1,
                event_id: "event-newest",
                stream_id: "local-replay/session",
                sequence: 2,
                correlation: { session_id: "conv-incomplete" },
                timestamp: "2026-01-01T00:00:01Z",
                semantics: "snapshot",
                type: "text",
                data: { text: "must not be installed alone" },
              }),
            ],
            cache_key: "revision-1",
            next_cursor: "revision-1:1",
            has_more: true,
          },
        })
        .mockResolvedValueOnce({
          status: "error",
          error: { message: "transcript changed" },
        });

      const reopened = useChatStore
        .getState()
        .openSession("Replacement Label", "/repo/root");
      expect(reopened).toBe(id);
      expect(useChatStore.getState().activeSessionId).toBe(id);
      expect(useChatStore.getState().sessions[id].messages).toEqual([]);
      expect(useChatStore.getState().sessions[id].providerReplay).toMatchObject(
        {
          loading: "initial",
          loaded: false,
        }
      );
      await vi.waitFor(() =>
        expect(useChatStore.getState().sessions[id].messages).toEqual([
          {
            kind: "assistant",
            text: "must not be installed alone",
            timestamp: "2026-01-01T00:00:01Z",
          },
        ])
      );
      expect(replay).toHaveBeenCalledTimes(1);
      expect(useChatStore.getState().sessions[id].providerReplay).toMatchObject(
        {
          cacheKey: "revision-1",
          nextCursor: "revision-1:1",
          hasMore: true,
          loading: null,
          loaded: true,
          error: null,
        }
      );

      await expect(
        useChatStore.getState().loadOlderReplayMessages(id)
      ).resolves.toBe(false);

      expect(replay).toHaveBeenCalledTimes(2);
      expect(useChatStore.getState().sessions[id].messages).toEqual([
        {
          kind: "assistant",
          text: "must not be installed alone",
          timestamp: "2026-01-01T00:00:01Z",
        },
      ]);
      expect(useChatStore.getState().sessions[id].providerReplay).toMatchObject(
        {
          nextCursor: "revision-1:1",
          hasMore: true,
          loading: null,
          error: "transcript changed",
        }
      );
    });

    it("does not move a live question after its replayed response", async () => {
      const id = useChatStore
        .getState()
        .openSession("Live Replay Order", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-live-order");
      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "question",
        timestamp: "2026-01-01T00:00:01Z",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "response",
        timestamp: "2026-01-01T00:00:02Z",
      });
      const replay = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValue({
          status: "ok",
          data: {
            events: [
              JSON.stringify({
                version: 1,
                event_id: "live-order-response",
                stream_id: "local-replay/session",
                sequence: 2,
                correlation: { session_id: "conv-live-order" },
                timestamp: "2026-01-01T00:00:02Z",
                semantics: "snapshot",
                type: "text",
                data: { text: "response" },
              }),
            ],
            cache_key: "revision-live-order",
            next_cursor: null,
            has_more: false,
          },
        });

      await expect(
        useChatStore.getState().selectPersistedSession(id)
      ).resolves.toBe(true);

      await vi.waitFor(() =>
        expect(useChatStore.getState().sessions[id].messages).toEqual([
          {
            kind: "user",
            text: "question",
            timestamp: "2026-01-01T00:00:01Z",
          },
          {
            kind: "assistant",
            text: "response",
            timestamp: "2026-01-01T00:00:02Z",
          },
        ])
      );
      expect(replay).toHaveBeenCalledTimes(1);
      expect(
        useChatStore.getState().sessions[id].providerReplay?.installedMessages
      ).toHaveLength(2);
    });

    it("automatically follows an empty deferred newest page", async () => {
      const id = useChatStore
        .getState()
        .openSession("Deferred Replay", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-deferred");
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      const replay = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce({
          status: "ok",
          data: {
            events: [],
            cache_key: "revision-deferred",
            next_cursor: "revision-deferred:end",
            has_more: true,
          },
        })
        .mockResolvedValueOnce({
          status: "ok",
          data: {
            events: [
              JSON.stringify({
                version: 1,
                event_id: "deferred-event",
                stream_id: "local-replay/session",
                sequence: 1,
                correlation: { session_id: "conv-deferred" },
                timestamp: "2026-01-01T00:00:01Z",
                semantics: "snapshot",
                type: "text",
                data: { text: "newest response" },
              }),
            ],
            cache_key: "revision-deferred",
            next_cursor: null,
            has_more: false,
          },
        });

      useChatStore.getState().openSession("Replacement Label", "/repo/root");

      await vi.waitFor(() =>
        expect(useChatStore.getState().sessions[id].messages).toEqual([
          {
            kind: "assistant",
            text: "newest response",
            timestamp: "2026-01-01T00:00:01Z",
          },
        ])
      );
      expect(replay).toHaveBeenCalledTimes(2);
      expect(replay).toHaveBeenNthCalledWith(
        2,
        expect.objectContaining({
          cursor: "revision-deferred:end",
        })
      );
      expect(useChatStore.getState().sessions[id].providerReplay).toMatchObject(
        {
          loaded: true,
          hasMore: false,
          nextCursor: null,
          loading: null,
          error: null,
        }
      );
    });

    it("clears the initial hydration state when the first replay page fails", async () => {
      const id = useChatStore
        .getState()
        .openSession("Failed Initial Replay", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-initial-fail");
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      const replay = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValue({
          status: "error",
          error: { message: "transcript unavailable" },
        });

      const reopened = useChatStore
        .getState()
        .openSession("Replacement Label", "/repo/root");
      expect(reopened).toBe(id);

      await vi.waitFor(() =>
        expect(
          useChatStore.getState().sessions[id].providerReplay
        ).toMatchObject({
          loading: null,
          loaded: false,
          error: "transcript unavailable",
        })
      );
      expect(replay).toHaveBeenCalledTimes(1);
      // Title regeneration derives from the replay state machine and must not
      // stay blocked by a stale hydration flag.
      const session = useChatStore.getState().sessions[id];
      expect(session.providerReplay?.loading).not.toBe("initial");
      const titleError = await doRegenerateSessionTitle(
        session,
        id,
        useChatStore.getState().setSessionTitleCandidate
      );
      expect(titleError).not.toBe(
        "Chat history is still loading. Try again in a moment."
      );
    });

    it("reopens steering messages by input identity, including identical text", async () => {
      const id = useChatStore
        .getState()
        .openSession("Steering Replay", "/repo/steering");
      const turnId = "existing-turn";
      const timestamp = "2026-01-01T00:00:05Z";
      const inputIds = ["steer:first", "steer:second"];
      useChatStore.getState().setProviderResumeId(id, "steering-conversation");
      for (const inputId of inputIds) {
        useChatStore.getState().addMessage(id, {
          kind: "user",
          text: "same text",
          inputId,
          turnId,
          timestamp,
        });
      }
      useChatStore.setState({ sessions: {}, activeSessionId: null });
      const replayed = [inputIds[0], ...inputIds].map((inputId, sequence) =>
        JSON.stringify({
          version: 1,
          event_id: `steering-${sequence}`,
          stream_id: "steering-stream",
          sequence,
          timestamp,
          semantics: "snapshot",
          type: "turn_input",
          correlation: { item_id: inputId, turn_id: "provider-turn" },
          data: {
            thread_id: "steering-conversation",
            content: "same text",
            provenance: "human",
          },
        })
      );
      const load = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValue({
          status: "ok",
          data: {
            events: replayed,
            cache_key: "steering-v1",
            next_cursor: null,
            has_more: false,
          },
        });
      useChatStore.getState().openSession("Steering Replay", "/repo/steering");
      await vi.waitFor(() => {
        expect(load).toHaveBeenCalled();
        expect(
          useChatStore.getState().sessions[id].providerReplay?.loading
        ).not.toBe("initial");
      });
      expect(useChatStore.getState().sessions[id].messages).toEqual(
        inputIds.map((inputId) => ({
          kind: "user",
          text: "same text",
          inputId,
          turnId,
          timestamp,
        }))
      );
    });

    it("keeps replay overlap in replay order and preserves duplicate occurrences", async () => {
      const id = useChatStore
        .getState()
        .openSession("Overlap Replay", "/repo/overlap");
      useChatStore.getState().setProviderResumeId(id, "conv-overlap");
      useChatStore.setState({ sessions: {}, activeSessionId: null });
      const event = (
        sequence: number,
        type: "turn_input" | "text",
        text: string
      ) =>
        JSON.stringify({
          version: 1,
          event_id: `overlap-${sequence}`,
          stream_id: "local-replay/overlap",
          sequence,
          correlation: {
            session_id: "conv-overlap",
            thread_id: "conv-overlap",
          },
          timestamp: `2026-01-01T00:00:0${sequence}Z`,
          semantics: "snapshot",
          type,
          data:
            type === "turn_input"
              ? {
                  thread_id: "conv-overlap",
                  content: text,
                  provenance: "human",
                }
              : { text },
        });
      let resolveReplay:
        | ((
            value: Awaited<
              ReturnType<typeof commands.loadLocalChatSessionReplay>
            >
          ) => void)
        | undefined;
      vi.spyOn(commands, "loadLocalChatSessionReplay").mockImplementation(
        () =>
          new Promise((resolve) => {
            resolveReplay = resolve;
          })
      );

      useChatStore.getState().openSession("Overlap Replay", "/repo/overlap");
      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "same",
        timestamp: "2026-01-01T00:00:10Z",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "reply",
        timestamp: "2026-01-01T00:00:11Z",
      });
      resolveReplay?.({
        status: "ok",
        data: {
          events: [
            event(1, "turn_input", "same"),
            event(2, "text", "reply"),
            event(3, "turn_input", "same"),
            event(4, "text", "reply"),
          ],
          cache_key: "overlap-revision",
          next_cursor: null,
          has_more: false,
        },
      });
      await vi.waitFor(() =>
        expect(
          useChatStore
            .getState()
            .sessions[
              id
            ].messages.map((message) => (message.kind === "user" || message.kind === "assistant" ? `${message.kind}:${message.text}` : message.kind))
        ).toEqual([
          "user:same",
          "assistant:reply",
          "user:same",
          "assistant:reply",
        ])
      );
      expect(useChatStore.getState().sessions[id].messages[2]).toMatchObject({
        timestamp: "2026-01-01T00:00:10Z",
      });
      expect(useChatStore.getState().sessions[id].messages[3]).toMatchObject({
        timestamp: "2026-01-01T00:00:11Z",
      });
    });

    it("ignores an earlier hydration after the same session is closed and reopened", async () => {
      const id = useChatStore
        .getState()
        .openSession("Hydration Generation", "/repo/generation");
      useChatStore.getState().setProviderResumeId(id, "conv-generation");
      useChatStore.setState({ sessions: {}, activeSessionId: null });
      const resolutions: Array<
        (
          value: Awaited<ReturnType<typeof commands.loadLocalChatSessionReplay>>
        ) => void
      > = [];
      vi.spyOn(commands, "loadLocalChatSessionReplay").mockImplementation(
        () =>
          new Promise((resolve) => {
            resolutions.push(resolve);
          })
      );
      const output = (text: string, revision: string) => ({
        status: "ok" as const,
        data: {
          events: [
            JSON.stringify({
              version: 1,
              event_id: `${revision}-event`,
              stream_id: "local-replay/generation",
              sequence: 1,
              correlation: { session_id: "conv-generation" },
              timestamp: "2026-01-01T00:00:01Z",
              semantics: "snapshot",
              type: "text",
              data: { text },
            }),
          ],
          cache_key: revision,
          next_cursor: null,
          has_more: false,
        },
      });

      useChatStore
        .getState()
        .openSession("Hydration Generation", "/repo/generation");
      await vi.waitFor(() => expect(resolutions).toHaveLength(1));
      useChatStore.getState().closeSession(id);
      useChatStore
        .getState()
        .openSession("Hydration Generation", "/repo/generation");
      await vi.waitFor(() => expect(resolutions).toHaveLength(2));
      resolutions[1](output("new request", "revision-new"));
      await vi.waitFor(() =>
        expect(useChatStore.getState().sessions[id].messages).toMatchObject([
          { kind: "assistant", text: "new request" },
        ])
      );
      resolutions[0](output("stale request", "revision-old"));
      await new Promise((resolve) => setTimeout(resolve, 0));

      expect(useChatStore.getState().sessions[id].messages).toMatchObject([
        { kind: "assistant", text: "new request" },
      ]);
      expect(
        useChatStore.getState().sessions[id].providerReplay?.cacheKey
      ).toBe("revision-new");
    });

    it("interrupts a hydrated partial item using its original turn identity", async () => {
      const id = useChatStore
        .getState()
        .openSession("Replay interruption", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-interrupted");
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      vi.spyOn(commands, "loadLocalChatSessionReplay").mockResolvedValueOnce({
        status: "ok",
        data: {
          events: [
            JSON.stringify({
              version: 1,
              event_id: "delta",
              stream_id: "stream",
              sequence: 1,
              correlation: { turn_id: "original-turn", item_id: "item" },
              timestamp: "2026-01-01T00:00:00Z",
              semantics: "delta",
              type: "text",
              data: { text: "**received**" },
            }),
          ],
          cache_key: "revision",
          next_cursor: null,
          has_more: false,
        },
      });
      useChatStore.getState().openSession("Replay interruption", "/repo/root");
      await vi.waitFor(() =>
        expect(useChatStore.getState().sessions[id].messages).toHaveLength(1)
      );
      useChatStore.getState().interruptStreamingAssistant(id, "original-turn");
      expect(useChatStore.getState().sessions[id].messages).toEqual([
        expect.objectContaining({
          text: "**received**",
          turnId: "original-turn",
          lifecycle: "interrupted",
          isPartial: false,
        }),
      ]);
    });

    it("reprojects prepended pages without splitting text deltas or tool pairs", async () => {
      const id = useChatStore
        .getState()
        .openSession("Paged Replay", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-paged");
      // Known settings keep transcript pagination lazy.
      useChatStore.getState().setSessionSpeedTier(id, "default");
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      const event = (
        sequence: number,
        type: string,
        data: Record<string, unknown>,
        semantics: "snapshot" | "delta" = "snapshot"
      ) =>
        JSON.stringify({
          version: 1,
          event_id: `event-${sequence}`,
          stream_id: "local-replay/session",
          sequence,
          correlation: {
            session_id: "conv-paged",
            thread_id: "conv-paged",
            turn_id: "turn-1",
          },
          timestamp: `2026-01-01T00:00:0${sequence}Z`,
          semantics,
          type,
          data,
        });
      vi.spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce({
          status: "ok",
          data: {
            events: [
              event(4, "text", { text: "lo" }, "delta"),
              event(5, "tool_output", {
                tool_call_id: "tool-1",
                output: "done",
                status: "completed",
              }),
            ],
            cache_key: "revision-paged",
            next_cursor: "revision-paged:3",
            has_more: true,
          },
        })
        .mockResolvedValueOnce({
          status: "ok",
          data: {
            events: [
              event(1, "turn_input", {
                thread_id: "conv-paged",
                content: "run it",
                provenance: "human",
              }),
              event(2, "text", { text: "hel" }, "delta"),
              event(3, "tool_call", {
                tool_call_id: "tool-1",
                name: "Bash",
                input: { command: "pwd" },
              }),
            ],
            cache_key: "revision-paged",
            next_cursor: null,
            has_more: false,
          },
        });

      useChatStore.getState().openSession("Replacement Label", "/repo/root");
      await vi.waitFor(() =>
        expect(useChatStore.getState().sessions[id].messages).toEqual([
          {
            kind: "assistant",
            turnId: "turn-1",
            text: "lo",
            timestamp: "2026-01-01T00:00:04Z",
          },
          {
            kind: "tool_result",
            toolId: "tool-1",
            result: "done",
            isError: false,
            timestamp: "2026-01-01T00:00:05Z",
          },
        ])
      );

      await expect(
        useChatStore.getState().loadOlderReplayMessages(id)
      ).resolves.toBe(true);

      expect(useChatStore.getState().sessions[id].messages).toEqual([
        {
          kind: "user",
          text: "run it",
          timestamp: "2026-01-01T00:00:01Z",
        },
        {
          kind: "assistant",
          turnId: "turn-1",
          text: "hello",
          timestamp: "2026-01-01T00:00:04Z",
        },
        {
          kind: "tool_call",
          toolName: "Bash",
          toolId: "tool-1",
          input: '{"command":"pwd"}',
          timestamp: "2026-01-01T00:00:03Z",
        },
        {
          kind: "tool_result",
          toolId: "tool-1",
          result: "done",
          isError: false,
          timestamp: "2026-01-01T00:00:05Z",
        },
      ]);
      expect(useChatStore.getState().sessions[id].providerReplay).toMatchObject(
        {
          hasMore: false,
          nextCursor: null,
          error: null,
          installedMessages: expect.any(Array),
        }
      );
      expect(
        useChatStore.getState().sessions[id].providerReplay?.installedMessages
      ).toHaveLength(4);
    });

    it("does not collapse identical replay and live occurrences while prepending", async () => {
      const id = useChatStore
        .getState()
        .openSession("Duplicate Replay", "/repo/duplicates");
      useChatStore.getState().setProviderResumeId(id, "conv-duplicates");
      // Known settings keep transcript pagination lazy.
      useChatStore.getState().setSessionSpeedTier(id, "default");
      useChatStore.setState({ sessions: {}, activeSessionId: null });
      const event = (sequence: number) =>
        JSON.stringify({
          version: 1,
          event_id: `duplicate-${sequence}`,
          stream_id: "local-replay/duplicates",
          sequence,
          correlation: { session_id: "conv-duplicates" },
          timestamp: `2026-01-01T00:00:0${sequence}Z`,
          semantics: "snapshot",
          type: "text",
          data: { text: "identical" },
        });
      vi.spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce({
          status: "ok",
          data: {
            events: [event(2), event(3)],
            cache_key: "duplicate-revision",
            next_cursor: "duplicate-revision:2",
            has_more: true,
          },
        })
        .mockResolvedValueOnce({
          status: "ok",
          data: {
            events: [event(1)],
            cache_key: "duplicate-revision",
            next_cursor: null,
            has_more: false,
          },
        });

      useChatStore
        .getState()
        .openSession("Duplicate Replay", "/repo/duplicates");
      await vi.waitFor(() =>
        expect(useChatStore.getState().sessions[id].messages).toHaveLength(2)
      );
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "identical",
        timestamp: "2026-01-01T00:00:04Z",
      });

      await expect(
        useChatStore.getState().loadOlderReplayMessages(id)
      ).resolves.toBe(true);
      expect(
        useChatStore
          .getState()
          .sessions[id].messages.map((message) => message.timestamp)
      ).toEqual([
        "2026-01-01T00:00:01Z",
        "2026-01-01T00:00:02Z",
        "2026-01-01T00:00:03Z",
        "2026-01-01T00:00:04Z",
      ]);
    });

    it("retains live tool and question enrichments when replay history is prepended", async () => {
      const id = useChatStore
        .getState()
        .openSession("Live Replay", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-live");
      // Known settings keep transcript pagination lazy.
      useChatStore.getState().setSessionSpeedTier(id, "default");
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      const event = (
        sequence: number,
        type: string,
        data: Record<string, unknown>
      ) =>
        JSON.stringify({
          version: 1,
          event_id: `live-event-${sequence}`,
          stream_id: "local-replay/session",
          sequence,
          correlation: {
            session_id: "conv-live",
            thread_id: "conv-live",
            turn_id: "turn-live",
          },
          timestamp: `2026-01-01T00:00:0${sequence}Z`,
          semantics: "snapshot",
          type,
          data,
        });
      vi.spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce({
          status: "ok",
          data: {
            events: [
              event(2, "tool_call", {
                tool_call_id: "tool-1",
                name: "Bash",
                input: { command: "pwd" },
              }),
            ],
            cache_key: "revision-live",
            next_cursor: "revision-live:1",
            has_more: true,
          },
        })
        .mockResolvedValueOnce({
          status: "ok",
          data: {
            events: [
              event(1, "turn_input", {
                thread_id: "conv-live",
                content: "inspect",
                provenance: "human",
              }),
            ],
            cache_key: "revision-live",
            next_cursor: null,
            has_more: false,
          },
        });

      useChatStore.getState().openSession("Replacement Label", "/repo/root");
      await vi.waitFor(() =>
        expect(useChatStore.getState().sessions[id].messages).toHaveLength(1)
      );
      useChatStore.getState().addMessage(id, {
        kind: "tool_call",
        toolName: "Bash",
        toolId: "tool-1",
        input: '{"timeout":30}',
        timestamp: "2026-01-01T00:00:04Z",
      });
      useChatStore.getState().addMessage(id, {
        kind: "user_question",
        requestId: "request-1",
        toolUseId: "ask-1",
        questions: [],
        originalQuestions: [],
        status: "pending",
        timestamp: "2026-01-01T00:00:05Z",
      });

      await expect(
        useChatStore.getState().loadOlderReplayMessages(id)
      ).resolves.toBe(true);

      const messages = useChatStore.getState().sessions[id].messages;
      expect(messages.map((message) => message.kind)).toEqual([
        "user",
        "tool_call",
        "user_question",
      ]);
      expect(messages[1]).toMatchObject({
        kind: "tool_call",
        toolId: "tool-1",
        timestamp: "2026-01-01T00:00:02Z",
      });
      expect(
        JSON.parse(
          (messages[1] as Extract<ChatMessage, { kind: "tool_call" }>).input
        )
      ).toEqual({ command: "pwd", timeout: 30 });
      expect(messages[2]).toMatchObject({
        kind: "user_question",
        requestId: "request-1",
        toolUseId: "ask-1",
        status: "pending",
      });
      expect(
        messages.some(
          (message) =>
            message.kind === "tool_call" &&
            message.toolName === "AskUserQuestion"
        )
      ).toBe(false);
    });

    it("keeps visible messages and session identity when an older page changes revision", async () => {
      const id = useChatStore
        .getState()
        .openSession("Changed Replay", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-changed");
      const newestMessage = {
        kind: "assistant" as const,
        text: "newest remains visible",
        timestamp: "2026-01-01T00:00:02Z",
      };
      useChatStore.setState((state) => ({
        sessions: {
          ...state.sessions,
          [id]: {
            ...state.sessions[id],
            messages: [newestMessage],
            providerReplay: {
              generation: 1,
              lines: ["newest-line"],
              cacheKey: "revision-before",
              nextCursor: "revision-before:1",
              hasMore: true,
              loading: null,
              loaded: true,
              error: null,
              installedMessages: [newestMessage],
              seenCursors: ["revision-before:1"],
            },
          },
        },
      }));
      vi.spyOn(commands, "loadLocalChatSessionReplay").mockResolvedValue({
        status: "ok",
        data: {
          events: [],
          cache_key: "revision-after",
          next_cursor: null,
          has_more: false,
        },
      });

      await expect(
        useChatStore.getState().loadOlderReplayMessages(id)
      ).resolves.toBe(false);

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        providerResumeId: "conv-changed",
        projectPath: "/repo/root",
        messages: [newestMessage],
        providerReplay: {
          cacheKey: "revision-before",
          nextCursor: null,
          hasMore: false,
          loading: null,
          error: "Provider transcript changed while older history was loading.",
        },
      });
    });

    it("persists selected model and records it as the last used model", () => {
      const id = useChatStore.getState().openSession("Task Model");

      useChatStore.getState().setSessionSelectedModel(id, "haiku");

      expect(useChatStore.getState().sessions[id].selectedModelId).toBe(
        "haiku"
      );
      expect(loadPersistedLocalChatSession(id)?.selectedModelId).toBe("haiku");
      expect(localStorage.getItem("local-chat-model:last-used:v1")).toBe(
        "haiku"
      );
    });

    it("clears the last used model when selection returns to CLI default", () => {
      const id = useChatStore.getState().openSession("Task Model");

      useChatStore.getState().setSessionSelectedModel(id, "haiku");
      useChatStore.getState().setSessionSelectedModel(id, null);

      expect(useChatStore.getState().sessions[id].selectedModelId).toBeNull();
      expect(loadPersistedLocalChatSession(id)?.selectedModelId).toBeNull();
      expect(localStorage.getItem("local-chat-model:last-used:v1")).toBeNull();
    });

    it("stores selected harness before start and clears provider-specific model state", () => {
      const id = useChatStore.getState().openSession("Task Provider");

      useChatStore.getState().setSessionSelectedModel(id, "sonnet");
      useChatStore.getState().setSessionReasoningEffort(id, "high");
      useChatStore.getState().setSessionSpeedTier(id, "fast");
      useChatStore.getState().setSessionPermissionMode(id, "plan");
      useChatStore.getState().setSessionModel(id, "claude-sonnet");
      useChatStore.getState().setSessionTokenUsage(id, { used: 10, max: 100 });
      useChatStore.getState().setSessionHarness(id, "codex");

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        harness: "codex",
        selectedModelId: undefined,
        selectedReasoningEffort: undefined,
        selectedSpeedTier: undefined,
        permissionMode: "default",
        model: undefined,
        tokenUsage: undefined,
      });
      expect(loadPersistedLocalChatSession(id)?.harness).toBe("codex");
      expect(localStorage.getItem("local-chat-model:last-used:v1")).toBeNull();
    });

    it("opens provider child threads on the parent's provider", async () => {
      const id = await useChatStore.getState().selectProviderThreadSession({
        harness: "claude",
        providerId: "openrouter",
        providerResumeId: "child-thread",
      });

      expect(useChatStore.getState().sessions[id!]).toMatchObject({
        harness: "claude",
        providerId: "openrouter",
        providerResumeId: "child-thread",
      });
    });

    it("hydrates the selected child and refreshes across page boundaries without mixing parent content", async () => {
      const parent = useChatStore.getState().openSession("Parent");
      useChatStore.getState().addMessage(parent, {
        kind: "assistant",
        text: "parent content",
        timestamp: "2026-01-01T00:00:00Z",
      });
      const line = (id: string, text: string) =>
        JSON.stringify({
          version: 1,
          event_id: id,
          stream_id: "child-replay",
          sequence: Number(id.slice(1)),
          correlation: {
            session_id: "child-thread",
            thread_id: "child-thread",
            item_id: id,
          },
          timestamp: "2026-01-01T00:00:00Z",
          semantics: "snapshot",
          type: "text",
          data: { text },
        });
      const page = (
        events: string[],
        key: string,
        cursor: string | null = null
      ) => ({
        status: "ok" as const,
        data: {
          events,
          cache_key: key,
          next_cursor: cursor,
          has_more: !!cursor,
        },
      });
      const replay = vi
        .spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce(page([line("e1", "child first")], "r1"));
      const id = await useChatStore.getState().selectProviderThreadSession({
        harness: "codex",
        providerResumeId: "child-thread",
      });
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(useChatStore.getState().sessions[id!].messages).toMatchObject([
        { kind: "assistant", text: "child first" },
      ]);
      replay
        .mockResolvedValueOnce(
          page([line("e3", "child latest")], "r2", "older")
        )
        .mockResolvedValueOnce(
          page([line("e1", "child first"), line("e2", "child middle")], "r2")
        );
      useChatStore.getState().refreshProviderThreadSession(id!);
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(replay).toHaveBeenLastCalledWith(
        expect.objectContaining({
          provider_resume_id: "child-thread",
          cursor: "older",
        })
      );
      expect(useChatStore.getState().sessions[id!].messages).toMatchObject([
        { text: "child first" },
        { text: "child middle" },
        { text: "child latest" },
      ]);
      replay.mockResolvedValueOnce(
        page([line("e3", "child latest")], "r2", "older")
      );
      useChatStore.getState().refreshProviderThreadSession(id!);
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(useChatStore.getState().sessions[id!].messages).toHaveLength(3);
      expect(useChatStore.getState().sessions[parent].messages).toMatchObject([
        { text: "parent content" },
      ]);
    });

    it("refreshes a changed durable child snapshot instead of treating its old replay as live", async () => {
      const line = (text: string) =>
        JSON.stringify({
          version: 1,
          event_id: "event-1",
          stream_id: "child-replay",
          sequence: 1,
          correlation: {
            session_id: "child-thread",
            thread_id: "child-thread",
            item_id: "answer-item",
          },
          timestamp: "2026-01-01T00:00:00Z",
          semantics: "snapshot",
          type: "text",
          data: { text, completion_status: "completed" },
        });
      const page = (text: string, key: string) => ({
        status: "ok" as const,
        data: {
          events: [line(text)],
          cache_key: key,
          next_cursor: null,
          has_more: false,
        },
      });
      vi.spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce(page("partial answer", "r1"))
        .mockResolvedValueOnce(page("complete answer", "r2"));
      const id = await useChatStore.getState().selectProviderThreadSession({
        harness: "codex",
        providerResumeId: "child-thread",
      });
      await new Promise((resolve) => setTimeout(resolve, 0));
      useChatStore.getState().refreshProviderThreadSession(id!);
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(useChatStore.getState().sessions[id!].messages).toMatchObject([
        { text: "complete answer" },
      ]);
    });

    it("keeps loaded history available during a background child refresh", async () => {
      const page = {
        status: "ok" as const,
        data: {
          events: [],
          cache_key: "revision",
          next_cursor: null,
          has_more: false,
        },
      };
      let resolve!: (value: typeof page) => void;
      vi.spyOn(commands, "loadLocalChatSessionReplay")
        .mockResolvedValueOnce(page)
        .mockImplementationOnce(
          () =>
            new Promise((done) => {
              resolve = done;
            })
        );
      const id = await useChatStore.getState().selectProviderThreadSession({
        harness: "codex",
        providerResumeId: "background-child",
      });
      await new Promise((done) => setTimeout(done, 0));
      useChatStore.getState().refreshProviderThreadSession(id!);
      expect(
        useChatStore.getState().sessions[id!].providerReplay
      ).toMatchObject({ loaded: true, loading: null });
      resolve(page);
      await new Promise((done) => setTimeout(done, 0));
      expect(
        useChatStore.getState().sessions[id!].providerReplay?.loading
      ).toBeNull();
    });

    it("locks harness changes after a backend or provider resume id exists", () => {
      const backendId = useChatStore.getState().openSession("Task Backend");
      useChatStore.getState().setBackendSessionId(backendId, "backend-1");
      useChatStore.getState().setSessionHarness(backendId, "codex");

      expect(useChatStore.getState().sessions[backendId].harness).toBe(
        "claude"
      );

      const resumeId = useChatStore.getState().startFreshSession("Task Resume");
      useChatStore.getState().setProviderResumeId(resumeId, "resume-1");
      useChatStore.getState().setSessionHarness(resumeId, "codex");

      expect(useChatStore.getState().sessions[resumeId].harness).toBe("claude");
    });

    it("reuses the matching project path when persisted sessions are already loaded", () => {
      useChatStore.setState({
        sessions: {
          "repo-a": {
            id: "repo-a",
            label: "Repo A",
            messages: [],
            status: "open",
            harness: "claude",
            backendSessionId: null,
            providerResumeId: "conv-a",
            projectPath: "/repo-a",
          },
          "repo-b": {
            id: "repo-b",
            label: "Repo B",
            messages: [],
            status: "open",
            harness: "claude",
            backendSessionId: null,
            providerResumeId: "conv-b",
            projectPath: "/repo-b",
          },
        },
        activeSessionId: null,
        panelOpen: false,
      });

      const reopened = useChatStore.getState().openSession("Repo B", "/repo-b");

      expect(reopened).toBe("repo-b");
      expect(useChatStore.getState().sessions[reopened].label).toBe("Repo B");
    });

    it("does not reuse an in-memory unscoped session for a requested project path", () => {
      useChatStore.setState({
        sessions: {
          noProject: {
            id: "noProject",
            label: "No Project",
            messages: [],
            status: "open",
            harness: "claude",
            backendSessionId: null,
            providerResumeId: "conv-no-project",
            projectPath: null,
          },
        },
        activeSessionId: null,
        panelOpen: false,
      });

      const opened = useChatStore.getState().openSession("Repo A", "/repo-a");

      expect(opened).not.toBe("noProject");
      expect(useChatStore.getState().sessions[opened]).toMatchObject({
        label: "Repo A",
        projectPath: "/repo-a",
        providerResumeId: null,
      });
    });

    it("reuses an in-memory no-project session when the requested project path is null", () => {
      useChatStore.setState({
        sessions: {
          noProject: {
            id: "noProject",
            label: "No Project",
            messages: [],
            status: "open",
            harness: "claude",
            backendSessionId: null,
            providerResumeId: "conv-no-project",
            projectPath: null,
          },
        },
        activeSessionId: null,
        panelOpen: false,
      });

      const opened = useChatStore.getState().openSession("New Chat", null);

      expect(opened).toBe("noProject");
      expect(useChatStore.getState().sessions[opened]).toMatchObject({
        label: "No Project",
        projectPath: null,
        providerResumeId: "conv-no-project",
      });
    });

    it("hydrates a locally closed session so it can resume", () => {
      const id = useChatStore.getState().openSession("Task One", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-closed");
      useChatStore.getState().markSessionClosed(id);
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });

      const reopened = useChatStore
        .getState()
        .openSession("Task One", "/repo/root");

      expect(reopened).toBe(id);
      expect(useChatStore.getState().sessions[reopened]).toMatchObject({
        status: "open",
        lifecycle: "closed",
        providerResumeId: "conv-closed",
      });
    });
  });

  describe("openDiscussionSession", () => {
    const open = () =>
      useChatStore.getState().openDiscussionSession({
        harness: "codex",
        providerId: "custom",
        projectPath: "/repo",
        discussionBinding: {
          parentChatId: "main",
          reviewThreadId: "thread",
          worktreePath: "/repo",
        },
      });

    it("adds a hidden discussion that is never listed or reused", () => {
      const id = open();
      const store = useChatStore.getState();

      expect(store.sessions[id]).toMatchObject({
        discussion: {
          parentChatId: "main",
          reviewThreadId: "thread",
          worktreePath: "/repo",
        },
        harness: "codex",
        providerId: "custom",
        projectPath: "/repo",
      });
      expect(store.activeSessionId).toBeNull();
      expect(store.paneLayout.order).toEqual([]);

      store.addMessage(id, {
        kind: "user",
        text: "Why?",
        timestamp: "2026-11-10T00:00:00.000Z",
      });
      void persistLocalChatSession(useChatStore.getState().sessions[id]);

      expect(loadPersistedLocalChatSession(id)).toBeNull();
      expect(useChatStore.getState().listLocalSessions("/repo")).toEqual([]);

      // Opening a chat for the same project never picks the discussion.
      expect(useChatStore.getState().openSession("Chat", "/repo")).not.toBe(id);
      expect(
        useChatStore.getState().openProjectSession("Chat", "/repo")
      ).not.toBe(id);
    });

    it("refuses direct association writes to a bound discussion", () => {
      const store = useChatStore.getState();
      const id = store.openDiscussionSession({
        harness: "claude",
        projectPath: "/repo",
        discussionBinding: {
          parentChatId: "main",
          reviewThreadId: "thread",
          worktreePath: "/checkout",
        },
      });
      const before = useChatStore.getState().sessions[id].association;
      store.setSessionAssociation(id, {
        ticketId: "ticket",
        entityLevel: "task",
      });
      expect(useChatStore.getState().sessions[id].association).toBe(before);
      expect(useChatStore.getState().listLocalSessions("/repo")).toEqual([]);
    });

    it("never becomes the active chat and is discarded by closeSession", () => {
      const chat = useChatStore.getState().openSession("Chat", "/repo");
      const id = open();

      useChatStore.getState().closeSession(chat);

      expect(useChatStore.getState().activeSessionId).toBeNull();

      useChatStore.getState().closeSession(id);

      expect(useChatStore.getState().sessions[id]).toBeUndefined();
    });

    it("drives no chat association", () => {
      const id = open();

      useChatStore.getState().setBackendSessionId(id, "backend");

      expect(associationDriverSessionIds(useChatStore.getState())).toEqual([]);
    });
  });

  describe("openProjectSession", () => {
    it.each(["new", "saved", "unassociated"] as const)(
      "keeps the creation or saved association for a %s conversation",
      (kind) => {
        const path = "/repo/main";
        const main = { path, branch: "trunk" };
        const secondary = { path: "/repo/secondary", branch: "feature" };
        const store = useChatStore.getState();
        const initial =
          kind === "new"
            ? null
            : store.openProjectSession(
                "New Chat",
                path,
                kind === "saved" ? secondary : null
              );
        if (initial) store.closeSession(initial);

        const id = initial
          ? store.openSession("New Chat", path, main)
          : store.openProjectSession("New Chat", path, main);
        if (initial) expect(id).toBe(initial);
        const session = useChatStore.getState().sessions[id];
        expect(session.messages).toEqual([]);
        if (kind === "unassociated") {
          expect(session.association).toBeNull();
        } else {
          const expected = kind === "saved" ? secondary : main;
          expect(session.association).toMatchObject({
            worktreePath: expected.path,
            branch: expected.branch,
          });
        }
        expect(loadPersistedLocalChatSession(id)?.association).toEqual(
          session.association
        );

        store.closeSession(id);
        expect(store.openSession("New Chat", path, main)).toBe(id);
        expect(useChatStore.getState().sessions[id].association).toEqual(
          session.association
        );
      }
    );

    it("creates and focuses a project-scoped session in the active pane", () => {
      const existing = useChatStore
        .getState()
        .openSession("Existing", "/other/project");

      const opened = useChatStore
        .getState()
        .openProjectSession("New Chat", "/target/project");

      expect(opened).not.toBe(existing);
      expect(useChatStore.getState().sessions[opened]).toMatchObject({
        label: "New Chat",
        projectPath: "/target/project",
        messages: [],
        providerResumeId: null,
      });
      expect(useChatStore.getState().activeSessionId).toBe(opened);
      expect(useChatStore.getState().paneLayout.order).toEqual([
        expect.objectContaining({ sessionId: opened }),
      ]);
      expect(useChatStore.getState().sessions[existing]).toBeDefined();
    });

    it("reuses only an empty session and leaves a non-empty project session intact", () => {
      const empty = useChatStore
        .getState()
        .openSession("Empty", "/target/project");
      const durable = useChatStore
        .getState()
        .startFreshSession("Durable", "/target/project");
      useChatStore.getState().addMessage(durable, {
        kind: "user",
        text: "Keep this conversation",
        timestamp: "2026-01-01T00:00:00Z",
      });

      const opened = useChatStore
        .getState()
        .openProjectSession("New Chat", "/target/project");

      expect(opened).toBe(empty);
      expect(useChatStore.getState().activeSessionId).toBe(empty);
      expect(useChatStore.getState().sessions[durable].messages).toEqual([
        {
          kind: "user",
          text: "Keep this conversation",
          timestamp: "2026-01-01T00:00:00Z",
        },
      ]);
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(2);
    });

    it("reuses an empty session when equivalent project paths differ by a trailing separator", () => {
      const existing = useChatStore
        .getState()
        .openSession("Empty", "/target/project/");

      const opened = useChatStore
        .getState()
        .openProjectSession("New Chat", "/target/project");

      expect(opened).toBe(existing);
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(1);
    });

    it("creates a new project session when the persisted session is untouched", () => {
      const persisted = useChatStore
        .getState()
        .openSession("Persisted empty", "/target/project");
      useChatStore.getState().closeSession(persisted);

      const opened = useChatStore
        .getState()
        .openProjectSession("New Chat", "/target/project");

      expect(opened).not.toBe(persisted);
      expect(useChatStore.getState().sessions[opened]).toMatchObject({
        label: "New Chat",
        projectPath: "/target/project",
        messages: [],
      });
      expect(useChatStore.getState().sessions[persisted]).toBeUndefined();
    });

    it("replaces only the active pane and reuses the new empty session on repeat clicks", () => {
      const preserved = useChatStore
        .getState()
        .openSession("Preserved", "/preserved/project");
      const durableTarget = useChatStore
        .getState()
        .startFreshSessionInNewTab("Durable target", "/target/project");
      useChatStore.getState().addMessage(durableTarget, {
        kind: "user",
        text: "Do not replace this conversation",
        timestamp: "2026-01-01T00:00:00Z",
      });
      const preservedPane = useChatStore.getState().paneLayout.order[0];
      expect(preservedPane.sessionId).toBe(preserved);

      useChatStore.getState().focusPane(preservedPane.id);
      const opened = useChatStore
        .getState()
        .openProjectSession("New Chat", "/target/project");
      const repeated = useChatStore
        .getState()
        .openProjectSession("New Chat", "/target/project");

      const state = useChatStore.getState();
      expect(repeated).toBe(opened);
      expect(state.paneLayout.order.map((pane) => pane.sessionId)).toEqual([
        opened,
        durableTarget,
      ]);
      expect(state.activeSessionId).toBe(opened);
      expect(state.sessions[durableTarget].messages).toEqual([
        {
          kind: "user",
          text: "Do not replace this conversation",
          timestamp: "2026-01-01T00:00:00Z",
        },
      ]);
    });
  });

  describe("closeSession", () => {
    it("removes the session from the store", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().closeSession(id);

      expect(useChatStore.getState().sessions[id]).toBeUndefined();
    });

    it("keeps durable resume state when closing the in-memory session", () => {
      const id = useChatStore.getState().openSession("T1", "/repo/root");
      useChatStore.getState().setProviderResumeId(id, "conv-close");
      useChatStore.getState().closeSession(id);

      const reopened = useChatStore.getState().openSession("T1", "/repo/root");

      expect(reopened).toBe(id);
      expect(useChatStore.getState().sessions[id].providerResumeId).toBe(
        "conv-close"
      );
    });

    it("selects the last remaining session when active session is closed", () => {
      const id1 = useChatStore.getState().openSession("T1");
      const id2 = useChatStore.getState().startFreshSession("T2");

      // id2 is now active
      expect(useChatStore.getState().activeSessionId).toBe(id2);

      useChatStore.getState().closeSession(id2);
      expect(useChatStore.getState().activeSessionId).toBe(id1);
    });

    it("closes the panel when the last session is closed", () => {
      const id = useChatStore.getState().openSession("T1");
      expect(useChatStore.getState().panelOpen).toBe(true);

      useChatStore.getState().closeSession(id);
      expect(useChatStore.getState().panelOpen).toBe(false);
      expect(useChatStore.getState().activeSessionId).toBeNull();
    });

    it("does nothing for non-existent session", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().closeSession("non-existent");

      expect(useChatStore.getState().sessions[id]).toBeDefined();
      expect(useChatStore.getState().activeSessionId).toBe(id);
    });

    it("does not change active session if non-active is closed", () => {
      const id1 = useChatStore.getState().openSession("T1");
      useChatStore.getState().startFreshSession("T2");
      const id3 = useChatStore.getState().startFreshSession("T3");

      // Make id1 active (not the last in the session list)
      useChatStore.getState().focusSession(id1);
      expect(useChatStore.getState().activeSessionId).toBe(id1);

      // Close id3 (non-active); active should remain id1, not jump to last session
      useChatStore.getState().closeSession(id3);
      expect(useChatStore.getState().activeSessionId).toBe(id1);
    });

    it("preserves panelOpen when other sessions remain", () => {
      useChatStore.getState().openSession("T1");
      const id2 = useChatStore.getState().startFreshSession("T2");
      expect(useChatStore.getState().panelOpen).toBe(true);

      useChatStore.getState().closeSession(id2);
      expect(useChatStore.getState().panelOpen).toBe(true);
    });
  });

  describe("focusSession", () => {
    it("sets the active session", () => {
      const id1 = useChatStore.getState().openSession("T1");
      useChatStore.getState().startFreshSession("T2");

      useChatStore.getState().focusSession(id1);
      expect(useChatStore.getState().activeSessionId).toBe(id1);
    });
  });

  describe("pane layout", () => {
    it("keeps single-pane behavior as the default", () => {
      const first = useChatStore.getState().openSession("First");
      const second = useChatStore.getState().startFreshSession("Second");

      expect(useChatStore.getState().activeSessionId).toBe(second);
      expect(useChatStore.getState().paneLayout.order).toMatchObject([
        { sessionId: second },
      ]);

      useChatStore.getState().focusSession(first);

      const state = useChatStore.getState();
      expect(state.activeSessionId).toBe(first);
      expect(state.paneLayout.order).toHaveLength(1);
      expect(state.paneLayout.order[0].sessionId).toBe(first);
      expect(state.paneLayout.activeId).toBe(state.paneLayout.order[0].id);
    });

    it("adds a fresh chat as a distinct tab", () => {
      const first = useChatStore.getState().openSession("First");
      const second = useChatStore
        .getState()
        .startFreshSessionInNewTab("Second");

      const state = useChatStore.getState();
      expect(state.activeSessionId).toBe(second);
      expect(state.paneLayout.order.map((pane) => pane.sessionId)).toEqual([
        first,
        second,
      ]);
      expect(
        new Set(state.paneLayout.order.map((pane) => pane.sessionId)).size
      ).toBe(2);
    });

    it("opens a new empty session beside an automatic empty chat", () => {
      const first = useChatStore
        .getState()
        .startFreshSession("New Chat", "/test/project");
      const second = useChatStore
        .getState()
        .startFreshSessionInNewTab("New Chat", "/test/project");

      const state = useChatStore.getState();
      expect(second).not.toBe(first);
      expect(Object.keys(state.sessions)).toHaveLength(2);
      expect(state.paneLayout.order.map((pane) => pane.sessionId)).toEqual([
        first,
        second,
      ]);
      expect(state.sessions[second].messages).toEqual([]);
      expect(state.sessions[second].hasUserMessage).toBe(false);
    });

    it("supports more than two distinct tabs", () => {
      const first = useChatStore.getState().openSession("First");
      const second = useChatStore
        .getState()
        .startFreshSessionInNewTab("Second");
      const third = useChatStore.getState().startFreshSessionInNewTab("Third");

      const state = useChatStore.getState();
      expect(state.activeSessionId).toBe(third);
      expect(state.paneLayout.order.map((pane) => pane.sessionId)).toEqual([
        first,
        second,
        third,
      ]);
      expect(
        new Set(state.paneLayout.order.map((pane) => pane.sessionId)).size
      ).toBe(3);
    });

    it("focuses an existing pane instead of binding one session twice", () => {
      const first = useChatStore.getState().openSession("First");
      const second = useChatStore
        .getState()
        .startFreshSessionInNewTab("Second");
      const [firstPane, secondPane] = useChatStore.getState().paneLayout.order;

      expect(
        useChatStore.getState().bindPaneToSession(firstPane.id, second)
      ).toBe(true);

      const state = useChatStore.getState();
      expect(state.paneLayout.order.map((pane) => pane.sessionId)).toEqual([
        first,
        second,
      ]);
      expect(state.paneLayout.activeId).toBe(secondPane.id);
      expect(state.activeSessionId).toBe(second);
    });

    it("closes a pane without deleting its session", () => {
      const first = useChatStore.getState().openSession("First");
      const second = useChatStore
        .getState()
        .startFreshSessionInNewTab("Second");
      const secondPane = useChatStore.getState().paneLayout.order[1];

      useChatStore.getState().closePane(secondPane.id);

      const state = useChatStore.getState();
      expect(state.sessions[second]).toBeDefined();
      expect(state.paneLayout.order).toEqual([
        expect.objectContaining({ sessionId: first }),
      ]);
      expect(state.activeSessionId).toBe(first);
    });
  });

  describe("local session management", () => {
    it("lists persisted local sessions for the requested project path", () => {
      const idA = useChatStore.getState().openSession("Repo A", "/repo-a");
      useChatStore.getState().addMessage(idA, {
        kind: "user",
        text: "from repo a",
        timestamp: "2026-01-01T00:00:00Z",
      });
      const idB = useChatStore.getState().openSession("Repo B", "/repo-b");
      useChatStore.getState().addMessage(idB, {
        kind: "user",
        text: "from repo b",
        timestamp: "2026-01-02T00:00:00Z",
      });

      expect(
        useChatStore
          .getState()
          .listLocalSessions("/repo-b")
          .map((session) => session.id)
      ).toEqual([idB]);
      expect(
        useChatStore.getState().listLocalSessions("/repo-b")[0]
      ).toMatchObject({
        label: "Repo B",
        projectPath: "/repo-b",
      });
    });

    it("hides an untouched session until a user message is added", () => {
      const id = useChatStore.getState().openSession("New Chat", "/repo");

      expect(useChatStore.getState().listLocalSessions("/repo")).toEqual([]);

      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "start here",
        timestamp: "2026-01-01T00:00:00Z",
      });

      expect(
        useChatStore
          .getState()
          .listLocalSessions("/repo")
          .map((session) => session.id)
      ).toEqual([id]);
      expect(useChatStore.getState().sessions[id].hasUserMessage).toBe(true);
    });

    it("selects a persisted session into the active store without duplicating it", async () => {
      persistLocalChatSession({
        id: "persisted",
        label: "Persisted Task",
        messages: [
          {
            kind: "user",
            text: "restore me",
            timestamp: "2026-01-01T00:00:00Z",
          },
        ],
        status: "open",
        harness: "claude",
        backendSessionId: "stale-backend",
        providerResumeId: "conv-resume",
        projectPath: "/repo",
      });

      await expect(
        useChatStore.getState().selectPersistedSession("persisted")
      ).resolves.toBe(true);
      expect(useChatStore.getState().activeSessionId).toBe("persisted");
      expect(Object.keys(useChatStore.getState().sessions)).toEqual([
        "persisted",
      ]);
      expect(useChatStore.getState().sessions.persisted).toMatchObject({
        backendSessionId: null,
        providerResumeId: "conv-resume",
        lifecycleError: null,
        streamingAssistant: null,
      });

      await expect(
        useChatStore.getState().selectPersistedSession("persisted")
      ).resolves.toBe(true);
      expect(Object.keys(useChatStore.getState().sessions)).toEqual([
        "persisted",
      ]);
    });

    it("normalizes legacy Claude-only permission modes in persisted Codex sessions", async () => {
      persistLocalChatSession({
        id: "legacy-codex-permission",
        label: "Legacy Codex permission",
        messages: [],
        status: "open",
        harness: "codex",
        backendSessionId: null,
        providerResumeId: null,
        permissionMode: "plan",
        projectPath: "/repo",
      });

      await expect(
        useChatStore
          .getState()
          .selectPersistedSession("legacy-codex-permission")
      ).resolves.toBe(true);

      expect(
        useChatStore.getState().sessions["legacy-codex-permission"]
          .permissionMode
      ).toBe("default");
      expect(
        loadPersistedLocalChatSession("legacy-codex-permission")?.permissionMode
      ).toBe("default");
    });

    it("focuses an already-loaded session without dropping live runtime state", async () => {
      const id = useChatStore.getState().openSession("Live Task", "/repo");
      useChatStore.getState().setBackendSessionId(id, "live-backend");
      useChatStore.getState().setSessionLifecycle(id, "streaming");

      await expect(
        useChatStore.getState().selectPersistedSession(id)
      ).resolves.toBe(true);

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        backendSessionId: "live-backend",
        lifecycle: "streaming",
      });
    });

    it("deletes one local session without removing unrelated persisted sessions", async () => {
      const keep = useChatStore.getState().openSession("Keep", "/repo");
      const remove = useChatStore
        .getState()
        .startFreshSession("Remove", "/repo");
      useChatStore.getState().setProviderResumeId(remove, "conv-remove");
      const staged = (id: string) => ({
        kind: "text" as const,
        id,
        responseId: "r",
        itemId: null,
        quote: "q",
        contextBefore: "",
        contextAfter: "",
        body: "b",
      });
      const { update } = usePendingCommentsStore.getState();
      update(`${remove}:/repo`, () => [staged("gone")]);
      update(`${remove}:/moved`, () => [staged("gone too")]);
      update(`${keep}:/repo`, () => [staged("kept")]);

      await useChatStore.getState().deleteLocalSession(remove);

      // Deleting a conversation clears its staged comments in every worktree.
      expect(usePendingCommentsStore.getState().byScope).toEqual({
        [`${keep}:/repo`]: [staged("kept")],
      });

      expect(loadPersistedLocalChatSession(remove)).toBeNull();
      expect(loadPersistedLocalChatSession(keep)?.id).toBe(keep);
      expect(useChatStore.getState().sessions[remove]).toBeUndefined();
      expect(useChatStore.getState().sessions[keep]).toBeDefined();
      expect(isLocalChatSessionCleared(remove)).toBe(true);
    });

    it("deletes a full tree including unloaded history and annotations, without closing a shared runtime twice", async () => {
      const root = useChatStore.getState().openSession("Root", "/repo");
      useChatStore.getState().setProviderResumeId(root, "root-thread");
      const child = useChatStore.getState().ensureProviderThreadSession({
        harness: "claude",
        providerResumeId: "child",
        ownerSessionId: root,
      });
      const grandchild = useChatStore.getState().ensureProviderThreadSession({
        harness: "claude",
        providerResumeId: "grandchild",
        ownerSessionId: child,
      });
      const sibling = useChatStore.getState().ensureProviderThreadSession({
        harness: "claude",
        providerResumeId: "sibling",
        ownerSessionId: root,
      });
      for (const id of [root, child, grandchild, sibling]) {
        useChatStore
          .getState()
          .setBackendSessionId(id, id === sibling ? "shared" : "runtime-" + id);
        await persistLocalChatSession(useChatStore.getState().sessions[id]);
      }
      useChatStore.getState().setBackendSessionId(child, "shared");
      const keep = useChatStore
        .getState()
        .startFreshSession("Unrelated", "/repo");
      const unloaded = {
        ...useChatStore.getState().sessions[grandchild],
        id: "unloaded",
        providerResumeId: "unloaded-thread",
        providerParentResumeId: "grandchild",
      };
      await persistLocalChatSession(unloaded);
      const close = vi.fn().mockResolvedValue(undefined);
      const deleting = useChatStore.getState().deleteLocalSession(root, close);
      expect(Object.keys(useChatStore.getState().sessions)).toEqual([keep]);
      await deleting;
      expect(close).toHaveBeenCalledTimes(3);
      for (const id of [root, child, grandchild, sibling, "unloaded"]) {
        expect(loadPersistedLocalChatSession(id)).toBeNull();
        expect(commands.deleteLocalChatAnnotations).toHaveBeenCalledWith(id);
        expect(isLocalChatSessionCleared(id)).toBe(true);
      }
      await useChatStore.getState().hydrateLocalSessionIndex();
      expect(Object.keys(useChatStore.getState().sessions)).toEqual([keep]);
      await useChatStore.getState().deleteLocalSession(root, close);
      expect(close).toHaveBeenCalledTimes(3);
    });

    it("deletes a child subtree, preserves its parent and sibling, and rejects late child creation", async () => {
      const root = useChatStore.getState().openSession("Root", "/repo");
      useChatStore.getState().setProviderResumeId(root, "root-thread");
      const child = useChatStore.getState().ensureProviderThreadSession({
        harness: "claude",
        providerResumeId: "child",
        ownerSessionId: root,
      });
      const grandchild = useChatStore.getState().ensureProviderThreadSession({
        harness: "claude",
        providerResumeId: "grandchild",
        ownerSessionId: child,
      });
      const sibling = useChatStore.getState().ensureProviderThreadSession({
        harness: "claude",
        providerResumeId: "sibling",
        ownerSessionId: root,
      });
      useChatStore.setState({
        panelOpen: true,
        activeSessionId: grandchild,
        paneLayout: {
          ...EMPTY_WORKSPACE,
          activeId: "child-pane",
          order: [
            { id: "root-pane", sessionId: root },
            { id: "child-pane", sessionId: grandchild },
          ],
        },
      });
      await useChatStore.getState().deleteLocalSession(child);
      expect(Object.keys(useChatStore.getState().sessions).sort()).toEqual(
        [root, sibling].sort()
      );
      expect(useChatStore.getState().activeSessionId).toBe(root);
      expect(useChatStore.getState().panelOpen).toBe(true);
      expect(
        useChatStore
          .getState()
          .paneLayout.order.every((p) => p.sessionId !== grandchild)
      ).toBe(true);
      useChatStore.getState().ensureProviderThreadSession({
        harness: "claude",
        providerResumeId: "child",
        ownerSessionId: root,
      });
      useChatStore.getState().ensureProviderThreadSession({
        harness: "claude",
        providerResumeId: "late",
        ownerSessionId: child,
      });
      expect(Object.keys(useChatStore.getState().sessions).sort()).toEqual(
        [root, sibling].sort()
      );
      await useChatStore.getState().deleteLocalSession(root);
      expect(useChatStore.getState().panelOpen).toBe(false);
      expect(useChatStore.getState().activeSessionId).toBeNull();
      expect(useChatStore.getState().paneLayout.order).toEqual([]);
    });

    it("drops a late replay response and streamed child text after subtree deletion", async () => {
      const root = useChatStore.getState().openSession("Root", "/repo");
      useChatStore.getState().setBackendSessionId(root, "root-backend");
      let resolve!: (
        value: Awaited<ReturnType<typeof commands.loadLocalChatSessionReplay>>
      ) => void;
      vi.spyOn(commands, "loadLocalChatSessionReplay").mockImplementation(
        () =>
          new Promise((done) => {
            resolve = done;
          })
      );
      vi.spyOn(commands, "loadLocalChatAnnotations").mockResolvedValue({
        status: "ok",
        data: [],
      });
      const child = await useChatStore.getState().selectProviderThreadSession({
        harness: "claude",
        providerResumeId: "child",
        projectPath: "/repo",
      });
      expect(child).not.toBeNull();
      await useChatStore.getState().deleteLocalSession(child!);
      resolve({
        status: "ok",
        data: {
          events: [],
          cache_key: "old",
          next_cursor: null,
          has_more: false,
        },
      });
      await new Promise((done) => setTimeout(done, 0));
      expect(
        routeLocalChatTextEvent({
          backend_session_id: "root-backend",
          harness: "claude",
          thread_id: "child",
          turn_id: "old-turn",
          is_root: false,
          parent_tool_use_id: null,
          text: "late",
          is_partial: false,
        })
      ).toBe(false);
      expect(useChatStore.getState().sessions[child!]).toBeUndefined();
      expect(useChatStore.getState().sessions[root].messages).toEqual([]);
      expect(loadPersistedLocalChatSession(child!)).toBeNull();
    });

    it("discovers never-opened descendants and clears their annotations even when runtime cleanup fails", async () => {
      const root = useChatStore.getState().openSession("Root", "/repo");
      useChatStore.getState().setProviderResumeId(root, "root-thread");
      useChatStore.getState().setBackendSessionId(root, "backend");
      const annotations = new Set([
        root,
        "local-chat-claude-unopened",
        "local-chat-claude-deeper",
        "unrelated",
      ]);
      vi.mocked(commands.deleteLocalChatAnnotations).mockImplementation(
        async (id) => {
          annotations.delete(id);
          return { status: "ok", data: null };
        }
      );
      vi.mocked(commands.discoverLocalChatChildSessions).mockImplementation(
        async (input) => ({
          status: "ok",
          data: (input.provider_resume_id === "root-thread"
            ? ["unopened"]
            : input.provider_resume_id === "unopened"
              ? ["deeper"]
              : []
          ).map((id) => ({
            provider_resume_id: id,
            spawn_tool_call_id: null,
            label: id,
            is_active: null,
          })),
        })
      );
      await expect(
        useChatStore.getState().deleteLocalSession(root, async () => {
          throw new Error("close failed");
        })
      ).rejects.toThrow("cleanup failed");
      expect(annotations).toEqual(new Set(["unrelated"]));
      expect(useChatStore.getState().sessions).toEqual({});
      expect(isLocalChatSessionCleared("local-chat-claude-deeper")).toBe(true);
      await useChatStore.getState().hydrateLocalSessionIndex();
      expect(useChatStore.getState().sessions).toEqual({});
    });

    it("activates the newest remaining local session when deleting the active one", async () => {
      const older = useChatStore.getState().openSession("Older", "/repo");
      useChatStore.getState().addMessage(older, {
        kind: "user",
        text: "old",
        timestamp: "2026-01-01T00:00:00Z",
      });
      const newer = useChatStore.getState().startFreshSession("Newer", "/repo");
      useChatStore.getState().addMessage(newer, {
        kind: "user",
        text: "new",
        timestamp: "2026-01-02T00:00:00Z",
      });
      const active = useChatStore
        .getState()
        .startFreshSession("Active", "/repo");

      await useChatStore.getState().deleteLocalSession(active);

      expect(useChatStore.getState().activeSessionId).toBe(newer);
    });

    it("starts a fresh local chat even when a matching project session already exists", () => {
      const existing = useChatStore.getState().openSession("Existing", "/repo");

      const fresh = useChatStore
        .getState()
        .startFreshSession("Task Chat", "/repo");

      expect(fresh).not.toBe(existing);
      expect(useChatStore.getState().activeSessionId).toBe(fresh);
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(2);
      expect(loadPersistedLocalChatSession(fresh)).toMatchObject({
        id: fresh,
        label: "Task Chat",
        providerResumeId: null,
      });
    });

    it("reuses the default empty session for the same project", () => {
      const first = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");

      const second = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");

      expect(second).toBe(first);
      expect(Object.keys(useChatStore.getState().sessions)).toEqual([first]);
      expect(useChatStore.getState().activeSessionId).toBe(first);
    });

    it("creates a new default session after the existing one becomes durable", () => {
      const first = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");
      useChatStore.getState().addMessage(first, {
        kind: "user",
        text: "keep this conversation",
        timestamp: "2026-01-01T00:00:00Z",
      });

      const second = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");

      expect(second).not.toBe(first);
      expect(useChatStore.getState().sessions[first].messages).toHaveLength(1);
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(2);
    });

    it("creates a new default session once the existing one has a discussion", () => {
      const first = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");
      const discussion = useChatStore.getState().openDiscussionSession({
        harness: "claude",
        projectPath: "/repo",
        discussionBinding: {
          parentChatId: first,
          reviewThreadId: "thread",
          worktreePath: "/repo",
        },
      });
      useChatStore.getState().addMessage(discussion, {
        kind: "user",
        text: "Why?",
        timestamp: "2026-01-01T00:00:00Z",
      });
      const saved = Object.values(useChatStore.getState().sessions).find(
        ({ id }) => id === discussion
      );
      if (!saved) throw new Error("expected the discussion session");
      void persistLocalChatSession(saved);

      const second = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");

      expect(second).not.toBe(first);
      expect(findPersistedDefaultEmptyLocalChatSession("/repo")?.id).not.toBe(
        first
      );

      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
        panelOpen: false,
        localSessionSummaries: {},
      });

      expect(
        useChatStore.getState().startFreshSession("New Chat", "/repo")
      ).not.toBe(first);
    });

    it("creates a new default session once the existing one's side column was used", () => {
      const first = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");
      useChatSideColumnStore.getState().show(first, "changes");
      useChatSideColumnStore.getState().close(first);

      const second = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");

      expect(second).not.toBe(first);
      expect(
        useChatSideColumnStore.getState().bySession[second]
      ).toBeUndefined();

      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
        panelOpen: false,
        localSessionSummaries: {},
      });

      expect(
        useChatStore.getState().startFreshSession("New Chat", "/repo")
      ).not.toBe(first);
    });

    it("reuses a persisted default session after runtime state is cleared", () => {
      const first = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
        panelOpen: false,
        localSessionSummaries: {},
      });

      const second = useChatStore
        .getState()
        .startFreshSession("New Chat", "/repo");

      expect(second).toBe(first);
      expect(useChatStore.getState().sessions[first].messages).toEqual([]);
      expect(useChatStore.getState().activeSessionId).toBe(first);
    });
  });

  describe("addMessage", () => {
    it("invalidates the spawn outline when the first agent call is inserted", () => {
      const id = useChatStore.getState().openSession("Spawn outline");
      // A session loaded by an older runtime may not have the derived
      // signature yet. The first relevant mutation must still invalidate it.
      useChatStore.setState({
        spawnOutlineRevisions: {},
        spawnOutlineSignatures: {},
      });

      useChatStore.getState().addMessage(id, {
        kind: "tool_call",
        toolName: "Agent",
        toolId: "agent-1",
        input: '{"description":"inspect"}',
        timestamp: "2026-01-01T00:00:00Z",
      });

      expect(useChatStore.getState().spawnOutlineRevisions[id]).toBe(1);
      expect(useChatStore.getState().spawnOutlineSignatures[id]).toContain(
        "agent-1"
      );
    });

    it("appends a message to the session", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "Hello",
        timestamp: "2024-01-01T00:00:00Z",
      });

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toHaveLength(1);
      expect(session.messages[0]).toEqual({
        kind: "user",
        text: "Hello",
        timestamp: "2024-01-01T00:00:00Z",
      });
      expect(session.updatedAt).toBe("2024-01-01T00:00:00Z");
    });

    it("coalesces parent-linked assistant deltas into one child transcript row", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "child ",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
        parentToolUseId: "agent-1",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "stream",
        timestamp: "2024-01-01T00:00:01Z",
        isPartial: true,
        parentToolUseId: "agent-1",
      });

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toEqual([
        {
          kind: "assistant",
          text: "child stream",
          timestamp: "2024-01-01T00:00:01Z",
          isPartial: true,
          parentToolUseId: "agent-1",
        },
      ]);
      expect(session.updatedAt).toBe("2024-01-01T00:00:01Z");
    });

    it("replaces parent-linked cumulative assistant snapshots while streaming", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "child",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
        parentToolUseId: "agent-1",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "child stream",
        timestamp: "2024-01-01T00:00:01Z",
        isPartial: true,
        parentToolUseId: "agent-1",
      });

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toEqual([
        {
          kind: "assistant",
          text: "child stream",
          timestamp: "2024-01-01T00:00:01Z",
          isPartial: true,
          parentToolUseId: "agent-1",
        },
      ]);
    });

    it("keeps separate child transcript rows across child tool activity", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "before",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
        parentToolUseId: "agent-1",
      });
      useChatStore.getState().addMessage(id, {
        kind: "tool_call",
        toolName: "Read",
        toolId: "tool-1",
        input: "{}",
        timestamp: "2024-01-01T00:00:01Z",
        parentToolUseId: "agent-1",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "after",
        timestamp: "2024-01-01T00:00:02Z",
        isPartial: true,
        parentToolUseId: "agent-1",
      });

      const session = useChatStore.getState().sessions[id];
      expect(session.messages.map((message) => message.kind)).toEqual([
        "assistant",
        "tool_call",
        "assistant",
      ]);
      expect(session.messages[2]).toMatchObject({
        kind: "assistant",
        text: "after",
        parentToolUseId: "agent-1",
      });
    });

    it("replaces accumulated parent-linked assistant deltas with their final materialized message", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "before ",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
        parentToolUseId: "agent-1",
      });
      useChatStore.getState().addMessage(id, {
        kind: "tool_call",
        toolName: "Read",
        toolId: "tool-1",
        input: "{}",
        timestamp: "2024-01-01T00:00:01Z",
        parentToolUseId: "agent-1",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "after",
        timestamp: "2024-01-01T00:00:02Z",
        isPartial: true,
        parentToolUseId: "agent-1",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "before after",
        timestamp: "2024-01-01T00:00:03Z",
        isPartial: false,
        parentToolUseId: "agent-1",
      });

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toEqual([
        {
          kind: "tool_call",
          toolName: "Read",
          toolId: "tool-1",
          input: "{}",
          timestamp: "2024-01-01T00:00:01Z",
          parentToolUseId: "agent-1",
        },
        {
          kind: "assistant",
          text: "before after",
          timestamp: "2024-01-01T00:00:03Z",
          isPartial: false,
          parentToolUseId: "agent-1",
        },
      ]);
    });

    it("ignores a duplicate parent-linked final assistant message", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "child answer",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: false,
        parentToolUseId: "agent-1",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "child answer",
        timestamp: "2024-01-01T00:00:01Z",
        isPartial: false,
        parentToolUseId: "agent-1",
      });

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toHaveLength(1);
      expect(session.messages[0]).toMatchObject({
        kind: "assistant",
        text: "child answer",
        parentToolUseId: "agent-1",
      });
    });

    it("updates an existing tool_call with the same toolId in place", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "tool_call",
        toolName: "Agent",
        toolId: "agent-1",
        input: '{"description":"Spawn agent","agent_nickname":"Pasteur"}',
        timestamp: "2024-01-01T00:00:00Z",
      });
      useChatStore.getState().addMessage(id, {
        kind: "tool_call",
        toolName: "Agent",
        toolId: "agent-1",
        input: '{"receiver_agents":[{"agent_nickname":"Pasteur"}]}',
        timestamp: "2024-01-01T00:00:01Z",
      });

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toHaveLength(1);
      expect(session.messages[0]).toEqual({
        kind: "tool_call",
        toolName: "Agent",
        toolId: "agent-1",
        input:
          '{"description":"Spawn agent","agent_nickname":"Pasteur","receiver_agents":[{"agent_nickname":"Pasteur"}]}',
        timestamp: "2024-01-01T00:00:00Z",
      });
      expect(session.updatedAt).toBe("2024-01-01T00:00:01Z");
    });

    it("does nothing for non-existent session", () => {
      useChatStore.getState().addMessage("non-existent", {
        kind: "user",
        text: "Hello",
        timestamp: "2024-01-01T00:00:00Z",
      });

      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(0);
    });

    it("tracks independently completing items and ignores duplicate terminal updates", () => {
      const id = useChatStore.getState().openSession("Keyed items");

      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        itemId: "item-a",
        turnId: "turn-1",
        text: "A partial",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
        lifecycle: "streaming",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        itemId: "item-b",
        turnId: "turn-1",
        text: "B partial",
        timestamp: "2024-01-01T00:00:01Z",
        isPartial: true,
        lifecycle: "streaming",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        itemId: "item-a",
        turnId: "turn-1",
        text: "A complete",
        timestamp: "2024-01-01T00:00:02Z",
        isPartial: false,
        lifecycle: "completed",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        itemId: "item-b",
        turnId: "turn-1",
        text: "B complete",
        timestamp: "2024-01-01T00:00:03Z",
        isPartial: false,
        lifecycle: "completed",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        itemId: "item-a",
        turnId: "turn-1",
        text: "fabricated duplicate",
        timestamp: "2024-01-01T00:00:04Z",
        isPartial: false,
        lifecycle: "completed",
      });

      expect(useChatStore.getState().sessions[id].messages).toEqual([
        expect.objectContaining({
          itemId: "item-a",
          text: "A complete",
          lifecycle: "completed",
          isPartial: false,
        }),
        expect.objectContaining({
          itemId: "item-b",
          text: "B complete",
          lifecycle: "completed",
          isPartial: false,
        }),
      ]);
    });

    it("commits interrupted item text without turning it into a successful completion", () => {
      const id = useChatStore.getState().openSession("Interrupted item");
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        itemId: "item-interrupted",
        turnId: "turn-2",
        text: "received before cancellation",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
        lifecycle: "streaming",
      });

      useChatStore
        .getState()
        .interruptStreamingAssistant(id, "turn-2", "item-interrupted");

      expect(useChatStore.getState().sessions[id].messages).toEqual([
        expect.objectContaining({
          itemId: "item-interrupted",
          text: "received before cancellation",
          lifecycle: "interrupted",
          isPartial: false,
        }),
      ]);
    });

    it("appends keyed delta segments even when a segment repeats the prefix", () => {
      const id = useChatStore.getState().openSession("Keyed delta");

      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        itemId: "item-delta",
        turnId: "turn-delta",
        text: "prefix",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
        lifecycle: "streaming",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        itemId: "item-delta",
        turnId: "turn-delta",
        text: "prefix suffix",
        timestamp: "2024-01-01T00:00:01Z",
        isPartial: true,
        lifecycle: "streaming",
      });

      expect(
        materializeLiveAssistantMessages(useChatStore.getState().sessions[id])
          .messages[0]
      ).toMatchObject({
        text: "prefixprefix suffix",
        lifecycle: "streaming",
      });
    });

    it("settles keyed items from a terminal event without fabricating text", () => {
      const id = useChatStore.getState().openSession("Keyed completion");

      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        itemId: "item-complete",
        turnId: "turn-complete",
        text: "received exactly",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
        lifecycle: "streaming",
      });
      useChatStore
        .getState()
        .completeAssistantMessage(id, "turn-complete", "item-complete");

      expect(useChatStore.getState().sessions[id].messages[0]).toMatchObject({
        itemId: "item-complete",
        text: "received exactly",
        lifecycle: "completed",
        isPartial: false,
      });
    });
  });

  describe("updateLastAssistantMessage", () => {
    it("does nothing for non-existent session", () => {
      useChatStore
        .getState()
        .updateLastAssistantMessage("non-existent", "text");
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(0);
    });

    it("stores partial text in the ephemeral streaming overlay", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().updateLastAssistantMessage(id, "Start");

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toEqual([]);
      expect(session.lifecycle).toBe("streaming");
      expect(session.streamingAssistant).toMatchObject({
        text: "Start",
      });
    });

    it("does not persist streaming partial assistant deltas", () => {
      const id = useChatStore.getState().openSession("T1", "/repo/root");

      useChatStore.getState().updateLastAssistantMessage(id, "partial");

      expect(
        useChatStore.getState().sessions[id].streamingAssistant?.text
      ).toBe("partial");
      expect(loadPersistedLocalChatSession(id)?.messages).toEqual([]);
    });

    it("does not leak partial overlay text when metadata persists mid-stream", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().updateLastAssistantMessage(id, "Hel");
      useChatStore.getState().updateLastAssistantMessage(id, "lo");
      useChatStore
        .getState()
        .setSessionUsage(id, "claude-sonnet-4", { used: 10, max: 200000 });

      const session = useChatStore.getState().sessions[id];
      expect(session.streamingAssistant?.text).toBe("Hello");
      expect(session.messages).toEqual([]);
      expect(loadPersistedLocalChatSession(id)?.messages).toEqual([]);
    });

    it("replaces cumulative streaming snapshots instead of appending them as deltas", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().updateLastAssistantMessage(id, "Hel");
      useChatStore.getState().updateLastAssistantMessage(id, "Hello");
      useChatStore.getState().updateLastAssistantMessage(id, "Hello world");

      const session = useChatStore.getState().sessions[id];
      expect(session.streamingAssistant?.text).toBe("Hello world");
      expect(session.messages).toEqual([]);
    });

    it("preserves finalized history identity and contents across repeated partial deltas", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "Earlier finalized answer",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: false,
      });
      const durableMessages = useChatStore.getState().sessions[id].messages;

      useChatStore.getState().updateLastAssistantMessage(id, "New");
      useChatStore.getState().updateLastAssistantMessage(id, "New answer");
      useChatStore.getState().updateLastAssistantMessage(id, "New answer!");

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toBe(durableMessages);
      expect(session.messages).toEqual([
        {
          kind: "assistant",
          text: "Earlier finalized answer",
          timestamp: "2024-01-01T00:00:00Z",
          isPartial: false,
        },
      ]);
      expect(session.streamingAssistant).toMatchObject({
        text: "New answer!",
      });
    });

    it("keeps durable user messages separate from the streaming overlay", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "Question",
        timestamp: "2024-01-01T00:00:00Z",
      });

      useChatStore.getState().updateLastAssistantMessage(id, "Answer");

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toEqual([
        {
          kind: "user",
          text: "Question",
          timestamp: "2024-01-01T00:00:00Z",
        },
      ]);
      expect(session.streamingAssistant?.text).toBe("Answer");
    });

    it("can commit an interrupted streaming overlay as one durable assistant message", () => {
      vi.useFakeTimers();
      vi.setSystemTime(new Date("2024-01-02T00:00:00Z"));
      const id = useChatStore.getState().openSession("T1", "/repo/root");

      useChatStore.getState().updateLastAssistantMessage(id, "Partial answer");
      useChatStore.setState((state) => ({
        sessions: {
          ...state.sessions,
          [id]: {
            ...state.sessions[id],
            streamingAssistant: {
              text: "Partial answer",
              timestamp: "2024-01-01T00:00:00Z",
            },
          },
        },
      }));
      useChatStore.getState().clearStreamingAssistant(id, true);

      const session = useChatStore.getState().sessions[id];
      expect(session.streamingAssistant).toBeNull();
      expect(session.messages).toMatchObject([
        {
          kind: "assistant",
          text: "Partial answer",
          isPartial: false,
        },
      ]);
      expect(session.messages[0].timestamp).toBe("2024-01-02T00:00:00.000Z");
      expect(session.updatedAt).toBe("2024-01-02T00:00:00.000Z");
      expect(loadPersistedLocalChatSession(id)?.messages).toEqual([]);
    });

    it("does not recommit streaming text when the final message is already durable", () => {
      const id = useChatStore.getState().openSession("T1", "/repo/root");

      useChatStore.getState().finalizeLastAssistantMessage(id, "Full answer");
      useChatStore.setState((state) => ({
        sessions: {
          ...state.sessions,
          [id]: {
            ...state.sessions[id],
            streamingAssistant: {
              text: "Full answer",
              timestamp: "2024-01-01T00:00:00Z",
            },
          },
        },
      }));

      useChatStore.getState().clearStreamingAssistant(id, true);

      const session = useChatStore.getState().sessions[id];
      expect(session.streamingAssistant).toBeNull();
      expect(session.messages).toMatchObject([
        {
          kind: "assistant",
          text: "Full answer",
          isPartial: false,
        },
      ]);
      expect(session.messages).toHaveLength(1);
      expect(loadPersistedLocalChatSession(id)?.messages).toEqual([]);
    });
  });

  describe("finalizeLastAssistantMessage", () => {
    it("does nothing for non-existent session", () => {
      useChatStore
        .getState()
        .finalizeLastAssistantMessage("non-existent", "text");
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(0);
    });

    it("pushes new complete message when last is not partial assistant", () => {
      vi.useFakeTimers();
      vi.setSystemTime(new Date("2024-01-02T00:00:00Z"));
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "Question",
        timestamp: "2024-01-01T00:00:00Z",
      });

      useChatStore.getState().finalizeLastAssistantMessage(id, "Full answer");

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toHaveLength(2);
      expect(session.messages[1]).toMatchObject({
        kind: "assistant",
        text: "Full answer",
        isPartial: false,
      });
      expect(session.updatedAt).toBe("2024-01-02T00:00:00.000Z");
    });

    it("pushes new complete message when session has no messages", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore
        .getState()
        .finalizeLastAssistantMessage(id, "Direct response");

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toHaveLength(1);
      expect(session.messages[0]).toMatchObject({
        kind: "assistant",
        text: "Direct response",
        isPartial: false,
      });
    });

    it("marks the partial message as complete", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "partial...",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
      });

      useChatStore.getState().finalizeLastAssistantMessage(id, "Full response");

      const session = useChatStore.getState().sessions[id];
      expect(session.messages).toHaveLength(1);
      expect(session.messages[0]).toMatchObject({
        kind: "assistant",
        text: "Full response",
        isPartial: false,
      });
    });

    it("does not persist the finalized assistant transcript", () => {
      const id = useChatStore.getState().openSession("T1", "/repo/root");
      useChatStore.getState().updateLastAssistantMessage(id, "partial");

      useChatStore.getState().finalizeLastAssistantMessage(id, "complete");

      expect(loadPersistedLocalChatSession(id)?.messages).toEqual([]);
    });

    it("does not duplicate a final message after an end event commits streamed text", () => {
      const id = useChatStore.getState().openSession("T1", "/repo/root");

      useChatStore.getState().updateLastAssistantMessage(id, "Full answer");
      useChatStore.getState().clearStreamingAssistant(id, true);
      useChatStore.getState().finalizeLastAssistantMessage(id, "Full answer");

      const session = useChatStore.getState().sessions[id];
      expect(session.streamingAssistant).toBeNull();
      expect(session.messages).toMatchObject([
        {
          kind: "assistant",
          text: "Full answer",
          isPartial: false,
        },
      ]);
      expect(session.messages).toHaveLength(1);
      expect(loadPersistedLocalChatSession(id)?.messages).toEqual([]);
    });

    it("replaces repeated partial deltas with one durable final assistant message", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().updateLastAssistantMessage(id, "Final");
      useChatStore.getState().updateLastAssistantMessage(id, "Final answer");
      useChatStore.getState().finalizeLastAssistantMessage(id, "Final answer");
      useChatStore.getState().finalizeLastAssistantMessage(id, "Final answer");

      const session = useChatStore.getState().sessions[id];
      expect(session.streamingAssistant).toBeNull();
      expect(session.messages).toEqual([
        expect.objectContaining({
          kind: "assistant",
          text: "Final answer",
          isPartial: false,
        }),
      ]);
    });

    it("keeps interim result, child-agent events, and later main answer distinct", () => {
      vi.useFakeTimers();
      vi.setSystemTime(new Date("2024-01-02T00:00:00Z"));
      const id = useChatStore.getState().openSession("T1", "/repo/root");
      useChatStore.getState().setSessionLifecycle(id, "streaming");
      useChatStore.getState().beginActiveTurn(id);
      useChatStore.getState().bindActiveTurn(id, "root-turn");

      useChatStore
        .getState()
        .updateLastAssistantMessage(id, "Agent launched and running");
      useChatStore.getState().clearStreamingAssistant(id, true);
      useChatStore
        .getState()
        .finalizeLastAssistantMessage(id, "Agent launched and running");

      useChatStore.getState().addMessage(id, {
        kind: "tool_call",
        toolName: "Task",
        toolId: "toolu_AGENT",
        input: '{"description":"Investigate"}',
        timestamp: "2024-01-02T00:00:01Z",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "Child ",
        timestamp: "2024-01-02T00:00:02Z",
        isPartial: true,
        parentToolUseId: "toolu_AGENT",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "answer",
        timestamp: "2024-01-02T00:00:03Z",
        isPartial: true,
        parentToolUseId: "toolu_AGENT",
      });
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "Child answer",
        timestamp: "2024-01-02T00:00:04Z",
        isPartial: false,
        parentToolUseId: "toolu_AGENT",
      });
      useChatStore
        .getState()
        .finalizeLastAssistantMessage(id, "Final main answer");

      const session = useChatStore.getState().sessions[id];
      expect(session.streamingAssistant).toBeNull();
      expect(session.lifecycle).toBe("streaming");
      expect(session.activeTurn).toMatchObject({
        turnId: "root-turn",
        phase: "active",
      });
      expect(session.messages).toEqual([
        {
          kind: "assistant",
          text: "Agent launched and running",
          timestamp: "2024-01-02T00:00:00.000Z",
          isPartial: false,
        },
        {
          kind: "tool_call",
          toolName: "Task",
          toolId: "toolu_AGENT",
          input: '{"description":"Investigate"}',
          timestamp: "2024-01-02T00:00:01Z",
        },
        {
          kind: "assistant",
          text: "Child answer",
          timestamp: "2024-01-02T00:00:04Z",
          isPartial: false,
          parentToolUseId: "toolu_AGENT",
        },
        {
          kind: "assistant",
          text: "Final main answer",
          timestamp: "2024-01-02T00:00:00.000Z",
          isPartial: false,
        },
      ]);
    });

    it("appends a fresh main-thread message instead of clobbering a trailing subagent partial", () => {
      const id = useChatStore.getState().openSession("T1");

      // A subagent's own streamed reply is still an open (partial) message
      // when the main agent's final text arrives.
      useChatStore.getState().addMessage(id, {
        kind: "assistant",
        text: "subagent typing...",
        timestamp: "2024-01-01T00:00:00Z",
        isPartial: true,
        parentToolUseId: "toolu_AGENT",
      });

      useChatStore.getState().finalizeLastAssistantMessage(id, "Main reply");

      const session = useChatStore.getState().sessions[id];
      // The subagent's partial is left untouched...
      expect(session.messages).toHaveLength(2);
      expect(session.messages[0]).toMatchObject({
        kind: "assistant",
        text: "subagent typing...",
        isPartial: true,
        parentToolUseId: "toolu_AGENT",
      });
      // ...and the main agent's reply lands as its OWN main-thread message,
      // not stamped with the subagent's parentToolUseId.
      expect(session.messages[1]).toMatchObject({
        kind: "assistant",
        text: "Main reply",
        isPartial: false,
      });
      expect(session.messages[1]).not.toHaveProperty("parentToolUseId");
    });
  });

  describe("markStreamingIfSending", () => {
    it("persists working/idle boundaries while keeping runtime lifecycle local", () => {
      const store = useChatStore.getState();
      const id = store.openSession("Activity", "/repo/root");
      store.setSessionLifecycle(id, "sending");
      expect(loadPersistedLocalChatSession(id)?.activityStatus).toBe("working");
      expect(loadPersistedLocalChatSession(id)?.lifecycle).toBe("idle");

      store.beginActiveTurn(id);
      store.setSessionLifecycle(id, "idle");
      expect(loadPersistedLocalChatSession(id)?.activityStatus).toBe("working");
      store.settleActiveTurn(id);
      expect(loadPersistedLocalChatSession(id)?.activityStatus).toBe("idle");

      store.setSessionCompaction(id, true);
      expect(loadPersistedLocalChatSession(id)?.activityStatus).toBe("working");
      store.setSessionCompaction(id, false);
      expect(loadPersistedLocalChatSession(id)?.activityStatus).toBe("idle");

      store.setSessionLifecycle(id, "streaming");
      store.setSessionLifecycle(id, "error", "failed");
      expect(loadPersistedLocalChatSession(id)?.activityStatus).toBe("idle");
      expect(useChatStore.getState().sessions[id].status).toBe("open");
    });

    it("upgrades sending sessions to streaming without persisting transcript state", () => {
      const id = useChatStore.getState().openSession("T1", "/repo/root");
      useChatStore.getState().setSessionLifecycle(id, "sending");

      useChatStore.getState().markStreamingIfSending(id);

      expect(useChatStore.getState().sessions[id].lifecycle).toBe("streaming");
      expect(loadPersistedLocalChatSession(id)?.lifecycle).toBe("idle");
    });

    it("does not overwrite idle or error lifecycle resolved by events", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().setSessionLifecycle(id, "idle");
      const idleSession = useChatStore.getState().sessions[id];
      useChatStore.getState().markStreamingIfSending(id);
      expect(useChatStore.getState().sessions[id]).toBe(idleSession);
      expect(useChatStore.getState().sessions[id].lifecycle).toBe("idle");

      useChatStore.getState().setSessionLifecycle(id, "error", "turn failed");
      const errorSession = useChatStore.getState().sessions[id];
      useChatStore.getState().markStreamingIfSending(id);
      expect(useChatStore.getState().sessions[id]).toBe(errorSession);
      expect(useChatStore.getState().sessions[id]).toMatchObject({
        lifecycle: "error",
        lifecycleError: "turn failed",
      });
    });
  });

  describe("active turn state", () => {
    it("tracks a locally accepted turn before binding its root turn ID", () => {
      const id = useChatStore.getState().openSession("T1");

      const localId = useChatStore.getState().beginActiveTurn(id);

      expect(localId).toMatch(/^local-turn-/);
      expect(useChatStore.getState().sessions[id].activeTurn).toEqual({
        localId,
        turnId: null,
        phase: "starting",
      });

      expect(useChatStore.getState().bindActiveTurn(id, "root-turn-1")).toBe(
        true
      );
      expect(useChatStore.getState().sessions[id].activeTurn).toEqual({
        localId,
        turnId: "root-turn-1",
        phase: "active",
      });
    });

    it("settles only a matching provider root turn", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().beginActiveTurn(id);
      useChatStore.getState().bindActiveTurn(id, "root-turn-2");

      expect(
        useChatStore.getState().settleActiveTurn(id, "stale-root-turn")
      ).toBe(false);
      expect(useChatStore.getState().sessions[id].activeTurn?.turnId).toBe(
        "root-turn-2"
      );

      expect(useChatStore.getState().settleActiveTurn(id, "root-turn-2")).toBe(
        true
      );
      expect(useChatStore.getState().sessions[id].activeTurn).toBeNull();
    });

    it("binds only a pending local turn and ignores repeat acknowledgements", () => {
      const id = useChatStore.getState().openSession("T1");
      expect(useChatStore.getState().bindActiveTurn(id, "root-turn-1")).toBe(
        false
      );
      expect(useChatStore.getState().sessions[id].activeTurn).toBeNull();

      const localId = useChatStore.getState().beginActiveTurn(id);
      expect(useChatStore.getState().bindActiveTurn(id, "root-turn-1")).toBe(
        true
      );
      expect(useChatStore.getState().bindActiveTurn(id, "root-turn-1")).toBe(
        false
      );

      expect(useChatStore.getState().sessions[id].activeTurn).toEqual({
        localId,
        turnId: "root-turn-1",
        phase: "active",
      });
    });

    it("re-points a stale binding when a different root turn starts", () => {
      const id = useChatStore.getState().openSession("T1");
      const localId = useChatStore.getState().beginActiveTurn(id);
      useChatStore.getState().bindActiveTurn(id, "root-turn-1");

      // The terminal event for root-turn-1 never arrived; a new root turn is
      // proof it is over. Refusing here would strand the session forever.
      expect(useChatStore.getState().bindActiveTurn(id, "root-turn-2")).toBe(
        true
      );
      expect(useChatStore.getState().sessions[id].activeTurn).toEqual({
        localId,
        turnId: "root-turn-2",
        phase: "active",
      });
    });

    it("does not persist runtime turn state", () => {
      const id = useChatStore.getState().openSession("T1", "/repo/root");
      useChatStore.getState().beginActiveTurn(id);
      useChatStore.getState().bindActiveTurn(id, "root-turn-1");

      expect(useChatStore.getState().sessions[id].activeTurn).not.toBeNull();
      expect(loadPersistedLocalChatSession(id)?.activeTurn).toBeUndefined();
    });

    it("moves an active turn to stopping only once", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().beginActiveTurn(id);
      useChatStore.getState().bindActiveTurn(id, "root-turn");

      expect(useChatStore.getState().markActiveTurnStopping(id)).toBe(true);
      expect(useChatStore.getState().sessions[id].activeTurn).toMatchObject({
        turnId: "root-turn",
        phase: "stopping",
      });
      expect(useChatStore.getState().markActiveTurnStopping(id)).toBe(false);
    });

    it("keeps a pre-acknowledgement stop disabled after binding the turn ID", () => {
      const id = useChatStore.getState().openSession("T1");
      const localId = useChatStore.getState().beginActiveTurn(id);

      expect(useChatStore.getState().markActiveTurnStopping(id)).toBe(true);
      expect(useChatStore.getState().bindActiveTurn(id, "root-turn")).toBe(
        true
      );
      expect(useChatStore.getState().sessions[id].activeTurn).toEqual({
        localId,
        turnId: "root-turn",
        phase: "stopping",
      });
      expect(useChatStore.getState().markActiveTurnStopping(id)).toBe(false);
    });

    it("restores only the matching stopping turn after a failed stop", () => {
      const id = useChatStore.getState().openSession("T1");
      const localId = useChatStore.getState().beginActiveTurn(id)!;
      useChatStore.getState().markActiveTurnStopping(id);

      expect(useChatStore.getState().restoreActiveTurn(id, "stale")).toBe(
        false
      );
      expect(useChatStore.getState().restoreActiveTurn(id, localId)).toBe(true);
      expect(useChatStore.getState().sessions[id].activeTurn).toMatchObject({
        localId,
        phase: "starting",
      });
    });
  });

  describe("setBackendSessionId", () => {
    it("sets the backend session ID", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().setBackendSessionId(id, "claude-session-abc");

      const session = useChatStore.getState().sessions[id];
      expect(session.backendSessionId).toBe("claude-session-abc");
    });

    it("does nothing for non-existent session", () => {
      useChatStore.getState().setBackendSessionId("non-existent", "abc");
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(0);
    });
  });

  describe("setProviderResumeId", () => {
    it("invalidates spawn filtering when the provider resume ID changes", () => {
      const id = useChatStore.getState().openSession("Provider thread");
      const before = useChatStore.getState().spawnOutlineRevisions[id] ?? 0;

      useChatStore.getState().setProviderResumeId(id, "conv-abc-123");

      expect(useChatStore.getState().spawnOutlineRevisions[id]).toBe(
        before + 1
      );
    });

    it("sets the conversation ID", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().setProviderResumeId(id, "conv-abc-123");

      const session = useChatStore.getState().sessions[id];
      expect(session.providerResumeId).toBe("conv-abc-123");
    });

    it("does nothing for non-existent session", () => {
      useChatStore.getState().setProviderResumeId("non-existent", "conv-1");
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(0);
    });
  });

  describe("setSessionModel", () => {
    it("stores the model name on the session", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().setSessionModel(id, "claude-opus-4-7");
      expect(useChatStore.getState().sessions[id].model).toBe(
        "claude-opus-4-7"
      );
    });

    it("does nothing for non-existent session", () => {
      useChatStore.getState().setSessionModel("non-existent", "m");
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(0);
    });

    it("does not update or persist when the model is unchanged", () => {
      const setItem = vi.spyOn(Storage.prototype, "setItem");
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().setSessionModel(id, "claude-opus-4-7");
      setItem.mockClear();

      const sessionBefore = useChatStore.getState().sessions[id];
      useChatStore.getState().setSessionModel(id, "claude-opus-4-7");

      expect(useChatStore.getState().sessions[id]).toBe(sessionBefore);
      expect(setItem).not.toHaveBeenCalled();
    });
  });

  describe("setSessionReasoningEffort", () => {
    it("stores the selected reasoning effort on the session", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().setSessionReasoningEffort(id, "high");
      expect(useChatStore.getState().sessions[id].selectedReasoningEffort).toBe(
        "high"
      );
      expect(loadPersistedLocalChatSession(id)?.selectedReasoningEffort).toBe(
        "high"
      );
    });

    it("normalizes an empty reasoning effort to provider default", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().setSessionReasoningEffort(id, "high");
      useChatStore.getState().setSessionReasoningEffort(id, "");
      expect(useChatStore.getState().sessions[id].selectedReasoningEffort).toBe(
        null
      );
      expect(
        loadPersistedLocalChatSession(id)?.selectedReasoningEffort
      ).toBeNull();
    });
  });

  describe("setSessionPersonality", () => {
    it("stores and persists the selected personality", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().setSessionPersonality(id, "Explanatory");

      expect(useChatStore.getState().sessions[id].selectedPersonality).toBe(
        "Explanatory"
      );
      expect(loadPersistedLocalChatSession(id)?.selectedPersonality).toBe(
        "Explanatory"
      );
    });

    it("normalizes an empty personality to provider default", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().setSessionPersonality(id, "Explanatory");
      useChatStore.getState().setSessionPersonality(id, "  ");

      expect(useChatStore.getState().sessions[id].selectedPersonality).toBe(
        null
      );
      expect(loadPersistedLocalChatSession(id)?.selectedPersonality).toBeNull();
    });
  });

  describe("setSessionTokenUsage", () => {
    it("stores used + max on the session", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore
        .getState()
        .setSessionTokenUsage(id, { used: 142_000, max: 1_000_000 });
      expect(useChatStore.getState().sessions[id].tokenUsage).toEqual({
        used: 142_000,
        max: 1_000_000,
      });
    });

    it("overwrites previous usage on later turns", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore
        .getState()
        .setSessionTokenUsage(id, { used: 100, max: 1_000_000 });
      useChatStore
        .getState()
        .setSessionTokenUsage(id, { used: 200, max: 1_000_000 });
      expect(useChatStore.getState().sessions[id].tokenUsage?.used).toBe(200);
    });

    it("does not update or persist when token usage is unchanged", () => {
      const setItem = vi.spyOn(Storage.prototype, "setItem");
      const id = useChatStore.getState().openSession("T1");
      useChatStore
        .getState()
        .setSessionTokenUsage(id, { used: 100, max: 1_000_000 });
      setItem.mockClear();

      const sessionBefore = useChatStore.getState().sessions[id];
      useChatStore
        .getState()
        .setSessionTokenUsage(id, { used: 100, max: 1_000_000 });

      expect(useChatStore.getState().sessions[id]).toBe(sessionBefore);
      expect(setItem).not.toHaveBeenCalled();
    });
  });

  describe("setSessionUsage", () => {
    it("sets model and tokenUsage together in one update", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().setSessionUsage(id, "claude-opus-4-7", {
        used: 142_000,
        max: 1_000_000,
      });
      const session = useChatStore.getState().sessions[id];
      expect(session.model).toBe("claude-opus-4-7");
      expect(session.tokenUsage).toEqual({ used: 142_000, max: 1_000_000 });
    });

    it("does nothing for non-existent session", () => {
      useChatStore
        .getState()
        .setSessionUsage("non-existent", "m", { used: 0, max: 0 });
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(0);
    });

    it("does not update or persist when model and usage are unchanged", () => {
      const setItem = vi.spyOn(Storage.prototype, "setItem");
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().setSessionUsage(id, "claude-opus-4-7", {
        used: 142_000,
        max: 1_000_000,
      });
      setItem.mockClear();

      const sessionBefore = useChatStore.getState().sessions[id];
      useChatStore.getState().setSessionUsage(id, "claude-opus-4-7", {
        used: 142_000,
        max: 1_000_000,
      });

      expect(useChatStore.getState().sessions[id]).toBe(sessionBefore);
      expect(setItem).not.toHaveBeenCalled();
    });
  });

  describe("markSessionClosed", () => {
    it("sets local lifecycle to closed without deleting a durable session", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "Hello",
        timestamp: "2024-01-01T00:00:00Z",
      });
      useChatStore.getState().setBackendSessionId(id, "backend-1");

      useChatStore.getState().markSessionClosed(id);

      const session = useChatStore.getState().sessions[id];
      expect(session.status).toBe("open");
      expect(session.lifecycle).toBe("closed");
      expect(session.backendSessionId).toBeNull();
    });

    it("drops empty closed sessions from runtime and local history", () => {
      const id = useChatStore.getState().openSession("T1", "/repo");
      useChatStore.getState().setBackendSessionId(id, "backend-1");

      useChatStore.getState().markSessionClosed(id);

      expect(useChatStore.getState().sessions[id]).toBeUndefined();
      expect(useChatStore.getState().activeSessionId).toBeNull();
      expect(useChatStore.getState().panelOpen).toBe(false);
      expect(loadPersistedLocalChatSession(id)).toBeNull();
      expect(useChatStore.getState().listLocalSessions("/repo")).toEqual([]);
    });

    it("preserves durable resume state when a backend session closes", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "Hello",
        timestamp: "2024-01-01T00:00:00Z",
      });
      useChatStore.getState().setProviderResumeId(id, "conv-keep");
      expect(loadPersistedLocalChatSession(id)).not.toBeNull();

      useChatStore.getState().markSessionClosed(id);

      expect(loadPersistedLocalChatSession(id)).toMatchObject({
        id,
        lifecycle: "closed",
        backendSessionId: null,
        providerResumeId: "conv-keep",
        messages: [],
      });
    });

    it("does nothing for non-existent session", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().markSessionClosed("non-existent");

      expect(useChatStore.getState().sessions[id].status).toBe("open");
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(1);
    });
  });

  describe("setSessionTitleCandidate", () => {
    it("keeps low-confidence candidates hidden while tracking the attempt", () => {
      const id = useChatStore.getState().openSession("New Chat");

      useChatStore.getState().setSessionTitleCandidate(id, {
        title: null,
        confidence: 0.12,
        sufficientSignal: false,
        userMessageCount: 1,
      });

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: null,
        titleStatus: "low_confidence",
        titleConfidence: 0.12,
        titleUserMessageCount: 1,
      });
      expect(loadPersistedLocalChatSession(id)).toMatchObject({
        title: null,
        titleStatus: "low_confidence",
        titleConfidence: 0.12,
        titleUserMessageCount: 1,
      });
    });

    it("freezes confident generated titles", () => {
      const id = useChatStore.getState().openSession("New Chat");

      useChatStore.getState().setSessionTitleCandidate(id, {
        title: "Fix Local Chat Titles",
        confidence: 0.86,
        sufficientSignal: true,
        userMessageCount: 2,
      });

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: "Fix Local Chat Titles",
        titleStatus: "generated",
        titleConfidence: 0.86,
        titleUserMessageCount: 2,
      });
    });

    it("accepts a candidate at the exact confidence threshold", () => {
      const id = useChatStore.getState().openSession("New Chat");

      useChatStore.getState().setSessionTitleCandidate(id, {
        title: "Exact Threshold Title",
        confidence: 0.72,
        sufficientSignal: true,
        userMessageCount: 1,
      });

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: "Exact Threshold Title",
        titleStatus: "generated",
        titleConfidence: 0.72,
      });
    });

    it("ignores a regeneration result from before the session was cleared", () => {
      const id = useChatStore.getState().openSession("New Chat");
      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "Old conversation",
        timestamp: "2026-01-01T00:00:00Z",
      });
      const beforeClear = useChatStore.getState().sessions[id];

      useChatStore.getState().clearMessages(id);
      useChatStore.getState().setSessionTitleCandidate(
        id,
        {
          title: "Stale Old Title",
          confidence: 0.95,
          sufficientSignal: true,
          userMessageCount: 1,
        },
        {
          replaceGenerated: true,
          expectedUpdatedAt: beforeClear.updatedAt,
          expectedMessageCount: beforeClear.messages.length,
        }
      );

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: null,
        titleStatus: "pending",
        messages: [],
      });
    });

    it("allows explicit regeneration to replace a generated title", () => {
      const id = useChatStore.getState().openSession("New Chat");
      useChatStore.getState().setSessionTitleCandidate(id, {
        title: "First Generated Title",
        confidence: 0.86,
        sufficientSignal: true,
        userMessageCount: 1,
      });

      useChatStore.getState().setSessionTitleCandidate(
        id,
        {
          title: "Regenerated Title",
          confidence: 0.72,
          sufficientSignal: true,
          userMessageCount: 2,
        },
        { replaceGenerated: true }
      );

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: "Regenerated Title",
        titleStatus: "generated",
        titleConfidence: 0.72,
        titleUserMessageCount: 2,
      });
    });

    it("persists manual titles and blocks later generated candidates", () => {
      const id = useChatStore.getState().openSession("New Chat");

      useChatStore.getState().setSessionManualTitle(id, "  Manual   title  ");
      useChatStore.getState().setSessionTitleCandidate(
        id,
        {
          title: "Later Generated Title",
          confidence: 0.95,
          sufficientSignal: true,
          userMessageCount: 3,
        },
        { replaceGenerated: true }
      );

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: "Manual title",
        titleStatus: "manual",
        titleConfidence: null,
      });
      expect(loadPersistedLocalChatSession(id)).toMatchObject({
        title: "Manual title",
        titleStatus: "manual",
      });
    });

    it("keeps a failed manual save out of the confirmed title state", async () => {
      vi.spyOn(commands, "saveLocalChatSessionIndex").mockResolvedValue({
        status: "error",
        error: { message: "disk full" },
      });
      const id = useChatStore.getState().openSession("New Chat");

      await expect(
        useChatStore.getState().setSessionManualTitle(id, "Unconfirmed title")
      ).resolves.toBe(false);

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: null,
        titleStatus: "pending",
      });
      expect(loadPersistedLocalChatSession(id)).toMatchObject({
        title: null,
        titleStatus: "pending",
      });
    });

    it("preserves the prior title when a blank manual title is submitted", () => {
      const id = useChatStore.getState().openSession("New Chat");
      useChatStore.getState().setSessionTitleCandidate(id, {
        title: "Existing Generated Title",
        confidence: 0.86,
        sufficientSignal: true,
        userMessageCount: 1,
      });

      useChatStore.getState().setSessionManualTitle(id, " \t ");

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: "Existing Generated Title",
        titleStatus: "generated",
        titleConfidence: 0.86,
      });
    });

    it("preserves a generated title when explicit regeneration is low confidence", () => {
      const id = useChatStore.getState().openSession("New Chat");
      useChatStore.getState().setSessionTitleCandidate(id, {
        title: "Existing Generated Title",
        confidence: 0.86,
        sufficientSignal: true,
        userMessageCount: 1,
      });

      useChatStore.getState().setSessionTitleCandidate(
        id,
        {
          title: null,
          confidence: 0.2,
          sufficientSignal: false,
          userMessageCount: 2,
        },
        { replaceGenerated: true }
      );

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: "Existing Generated Title",
        titleStatus: "generated",
        titleConfidence: 0.86,
      });
    });

    it("restores a manual title through persisted session selection", async () => {
      const id = useChatStore.getState().openSession("New Chat");
      useChatStore.getState().setSessionManualTitle(id, "Keep This Title");
      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
        localSessionSummaries: {},
      });

      await expect(
        useChatStore.getState().selectPersistedSession(id)
      ).resolves.toBe(true);

      expect(useChatStore.getState().sessions[id]).toMatchObject({
        title: "Keep This Title",
        titleStatus: "manual",
      });
    });

    it("freezes the mini-panel summary after a generated title is set", () => {
      const id = useChatStore.getState().openSession("New Chat");
      useChatStore.getState().setSessionTitleCandidate(id, {
        title: "Fix Local Chat Titles",
        confidence: 0.86,
        sufficientSignal: true,
        userMessageCount: 2,
      });
      const frozenSummary = useChatStore.getState().localSessionSummaries[id];

      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "follow-up",
        timestamp: "2026-01-02T00:00:00Z",
      });

      expect(useChatStore.getState().localSessionSummaries[id]).toBe(
        frozenSummary
      );
      expect(useChatStore.getState().localSessionSummaries[id]).toMatchObject({
        title: "Fix Local Chat Titles",
        updatedAt: frozenSummary.updatedAt,
        messageCount: frozenSummary.messageCount,
      });
      expect(loadPersistedLocalChatSession(id)).toMatchObject({
        updatedAt: "2026-01-02T00:00:00Z",
        messageCount: 1,
      });
    });

    it("does not overwrite a frozen generated title", () => {
      const id = useChatStore.getState().openSession("New Chat");
      useChatStore.getState().setSessionTitleCandidate(id, {
        title: "Fix Local Chat Titles",
        confidence: 0.86,
        sufficientSignal: true,
        userMessageCount: 2,
      });

      useChatStore.getState().setSessionTitleCandidate(id, {
        title: "Different Title",
        confidence: 0.92,
        sufficientSignal: true,
        userMessageCount: 3,
      });

      expect(useChatStore.getState().sessions[id].title).toBe(
        "Fix Local Chat Titles"
      );
      expect(useChatStore.getState().sessions[id].titleUserMessageCount).toBe(
        2
      );
    });
  });

  describe("clearMessages", () => {
    it("invalidates spawn metadata when clearing a session", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().addMessage(id, {
        kind: "tool_call",
        toolName: "Agent",
        toolId: "agent-clear",
        input: "{}",
        timestamp: "2024-01-01T00:00:00Z",
      });
      const before = useChatStore.getState().spawnOutlineRevisions[id] ?? 0;

      useChatStore.getState().clearMessages(id);

      expect(useChatStore.getState().spawnOutlineRevisions[id]).toBe(
        before + 1
      );
      expect(useChatStore.getState().spawnOutlineSignatures[id]).not.toContain(
        "agent-clear"
      );
    });

    it("empties durable messages and removes the streaming tail", () => {
      const id = useChatStore.getState().openSession("T1");

      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "Hello",
        timestamp: "2024-01-01T00:00:00Z",
      });
      useChatStore.getState().updateLastAssistantMessage(id, "In progress");

      expect(useChatStore.getState().sessions[id].messages).toHaveLength(1);
      expect(
        useChatStore.getState().sessions[id].streamingAssistant
      ).toMatchObject({ text: "In progress" });

      useChatStore.getState().clearMessages(id);
      expect(useChatStore.getState().sessions[id]).toMatchObject({
        messages: [],
        streamingAssistant: null,
        lifecycle: "idle",
      });
    });

    it("deletes durable resume state so cleared chats are not restored", () => {
      const id = useChatStore.getState().openSession("T1", "/repo/root");
      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "remove me",
        timestamp: "2026-01-01T00:00:00Z",
      });
      useChatStore.getState().setBackendSessionId(id, "backend-clear");
      useChatStore.getState().setProviderResumeId(id, "conv-clear");
      expect(loadPersistedLocalChatSession(id)?.providerResumeId).toBe(
        "conv-clear"
      );

      useChatStore.getState().clearMessages(id);

      expect(loadPersistedLocalChatSession(id)).toBeNull();
      expect(useChatStore.getState().sessions[id]).toMatchObject({
        messages: [],
        backendSessionId: null,
        providerResumeId: null,
        status: "open",
      });

      useChatStore.setState({
        sessions: {},
        activeSessionId: null,
        panelOpen: false,
      });
      const reopened = useChatStore.getState().openSession("T1", "/repo/root");

      expect(reopened).not.toBe(id);
      expect(useChatStore.getState().sessions[reopened].messages).toEqual([]);
      expect(
        useChatStore.getState().sessions[reopened].providerResumeId
      ).toBeNull();
    });

    it("does nothing for non-existent session", () => {
      const id = useChatStore.getState().openSession("T1");
      useChatStore.getState().addMessage(id, {
        kind: "user",
        text: "Hello",
        timestamp: "2024-01-01T00:00:00Z",
      });

      useChatStore.getState().clearMessages("non-existent");
      expect(useChatStore.getState().sessions[id].messages).toHaveLength(1);
      expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(1);
    });
  });

  describe("structured user questions", () => {
    it("replaces a matching generic AskUserQuestion row and tracks resolution", () => {
      const id = useChatStore.getState().openSession("Question");
      useChatStore.getState().addMessage(id, {
        kind: "tool_call",
        toolName: "AskUserQuestion",
        toolId: "tool-1",
        input: "{}",
        timestamp: "2026-07-14T00:00:00Z",
      });
      useChatStore.getState().addMessage(id, {
        kind: "user_question",
        requestId: "req-1",
        toolUseId: "tool-1",
        questions: [],
        originalQuestions: [],
        inputError: "invalid",
        status: "pending",
        timestamp: "2026-07-14T00:00:01Z",
      });

      expect(useChatStore.getState().sessions[id].messages).toEqual([
        expect.objectContaining({ kind: "user_question", requestId: "req-1" }),
      ]);

      useChatStore.getState().addMessage(id, {
        kind: "tool_result",
        toolId: "tool-1",
        result: "answer received",
        isError: false,
        timestamp: "2026-07-14T00:00:02Z",
      });
      expect(useChatStore.getState().sessions[id].messages).toHaveLength(1);

      useChatStore.getState().resolveUserQuestion(id, "req-1");
      expect(useChatStore.getState().sessions[id].messages[0]).toMatchObject({
        kind: "user_question",
        status: "resolved",
      });
    });

    it("marks pending cards unavailable when the backend exits", () => {
      const id = useChatStore.getState().openSession("Question");
      useChatStore.getState().addMessage(id, {
        kind: "user_question",
        requestId: "req-1",
        toolUseId: "tool-1",
        questions: [],
        originalQuestions: [],
        status: "pending",
        timestamp: "2026-07-14T00:00:00Z",
      });
      useChatStore.getState().markPendingUserQuestionsUnavailable(id);
      expect(useChatStore.getState().sessions[id].messages[0]).toMatchObject({
        status: "unavailable",
      });
    });
  });

  describe("togglePanel / setPanelOpen", () => {
    it("toggles the panel open state", () => {
      expect(useChatStore.getState().panelOpen).toBe(false);

      useChatStore.getState().togglePanel();
      expect(useChatStore.getState().panelOpen).toBe(true);

      useChatStore.getState().togglePanel();
      expect(useChatStore.getState().panelOpen).toBe(false);
    });

    it("sets panel open state explicitly", () => {
      useChatStore.getState().setPanelOpen(true);
      expect(useChatStore.getState().panelOpen).toBe(true);

      useChatStore.getState().setPanelOpen(false);
      expect(useChatStore.getState().panelOpen).toBe(false);
    });
  });

  describe("closing chats", () => {
    it("forgets a closed chat's saved view", () => {
      const id = useChatStore.getState().openSession("Chat", "/repo");
      saveChatFocusArea(id, "transcript");
      useChatStore.getState().closeSession(id);
      expect(chatFocusArea(id)).toBe("composer");
    });

    it("forgets every saved view on reset", () => {
      const id = useChatStore.getState().openSession("Chat", "/repo");
      saveChatFocusArea(id, "side");
      useChatStore.getState().reset();
      expect(chatFocusArea(id)).toBe("composer");
    });

    it("shows the session left active in a tab when the last tab's session goes", () => {
      const kept = useChatStore.getState().openSession("Kept", "/kept");
      const shown = useChatStore.getState().openSession("Shown", "/shown");
      useChatStore.setState({
        paneLayout: {
          order: [{ id: "only", sessionId: shown }],
          activeId: "only",
        },
        activeSessionId: shown,
      });

      useChatStore.getState().closeSession(shown);

      const state = useChatStore.getState();
      expect(state.activeSessionId).toBe(kept);
      expect(state.paneLayout.order).toEqual([
        { id: state.paneLayout.activeId, sessionId: kept },
      ]);
    });
  });

  describe("openGateSession", () => {
    const gate = {
      task_run_id: "run-1",
      step_name: "approve",
      execution_id: "exec-1",
      artifact: "approval",
      instructions: "Ship v2?",
      output_schema: null,
    };

    it("creates a focused chat bound to the gate", () => {
      const { sessionId, created } = useChatStore
        .getState()
        .openGateSession(gate, "/repo");

      const state = useChatStore.getState();
      expect(created).toBe(true);
      expect(state.activeSessionId).toBe(sessionId);
      expect(state.panelOpen).toBe(true);
      expect(state.sessions[sessionId]).toMatchObject({
        label: "Resolve approve",
        projectPath: "/repo",
        gate,
      });
      expect(loadPersistedLocalChatSession(sessionId)?.gate).toEqual(gate);
    });

    it("reopens the same chat for the run's step and rebinds the execution", () => {
      const first = useChatStore.getState().openGateSession(gate, "/repo");
      useChatStore.getState().openSession("Other", "/elsewhere");

      const again = useChatStore
        .getState()
        .openGateSession({ ...gate, execution_id: "exec-2" }, "/repo");

      expect(again).toEqual({
        sessionId: first.sessionId,
        created: false,
        gateChanged: true,
      });
      const state = useChatStore.getState();
      expect(state.activeSessionId).toBe(first.sessionId);
      expect(state.sessions[first.sessionId].gate?.execution_id).toBe("exec-2");
    });

    it("reopens a persisted gate chat after its tab was closed", () => {
      const first = useChatStore.getState().openGateSession(gate, "/repo");
      useChatStore.getState().closeSession(first.sessionId);
      expect(useChatStore.getState().sessions[first.sessionId]).toBeUndefined();

      const again = useChatStore.getState().openGateSession(gate, "/repo");

      expect(again).toEqual({
        sessionId: first.sessionId,
        created: false,
        gateChanged: false,
      });
      expect(useChatStore.getState().activeSessionId).toBe(first.sessionId);
    });

    it("opens a gate chat in its own tab, keeping the active one open", () => {
      useChatStore.getState().openSession("Other", "/elsewhere");
      const before = useChatStore.getState().paneLayout.order;

      const { sessionId } = useChatStore
        .getState()
        .openGateSession(gate, "/repo");

      const { paneLayout } = useChatStore.getState();
      expect(paneLayout.order).toHaveLength(before.length + 1);
      expect(paneLayout.order.slice(0, before.length)).toEqual(before);
      expect(
        paneLayout.order.find((pane) => pane.id === paneLayout.activeId)
      ).toMatchObject({ sessionId });
    });

    it("adds one tab for a gate chat however many are open", () => {
      const ids = Array.from({ length: 20 }, (_, index) =>
        useChatStore.getState().openSession(`Chat ${index}`, `/repo-${index}`)
      );
      useChatStore.setState({
        paneLayout: {
          order: ids.map((id) => ({ id: `tab-${id}`, sessionId: id })),
          activeId: `tab-${ids[5]}`,
        },
        activeSessionId: ids[5],
      });
      const before = useChatStore.getState().paneLayout.order;
      expect(before).toHaveLength(20);

      const { sessionId } = useChatStore
        .getState()
        .openGateSession(gate, "/repo");

      const { paneLayout } = useChatStore.getState();
      expect(paneLayout.order).toHaveLength(21);
      expect(paneLayout.order.filter((pane) => before.includes(pane))).toEqual(
        before
      );
      expect(
        paneLayout.order.find((pane) => pane.id === paneLayout.activeId)
      ).toMatchObject({ sessionId });
    });

    it("keeps separate chats for different gates", () => {
      const first = useChatStore.getState().openGateSession(gate, "/repo");
      const other = useChatStore
        .getState()
        .openGateSession({ ...gate, step_name: "review" }, "/repo");

      expect(other.created).toBe(true);
      expect(other.sessionId).not.toBe(first.sessionId);
    });
  });
});
