import { beforeEach, expect, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { LocalChatHarnessKind, PermissionMode } from "../bindings";
import { useChatStore, type ChatSession } from "../stores/chatStore";
import { sessionLaunchInput } from "./localChatLaunch";
import { localChatTurnSettings } from "./useLocalChat";

interface RecordingTarget { worktreePath: string | null; branch: string | null }
vi.mock("./useChatAssociation", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./useChatAssociation")>()),
  associationRecordingTarget: (a: unknown) => (a as RecordingTarget | undefined) ?? { worktreePath: null, branch: null },
}));

const MODES: PermissionMode[] = ["acceptEdits", "auto", "bypassPermissions", "default", "dontAsk", "plan"];
const HARNESS_MODES: Record<LocalChatHarnessKind, readonly PermissionMode[]> = { claude: MODES, acp: MODES, codex: ["default", "auto", "bypassPermissions"] };
const HARNESSES: LocalChatHarnessKind[] = ["claude", "codex", "acp"];
const WORKTREE = "/project-worktree";
const expectedMode = (h: LocalChatHarnessKind, m: PermissionMode): PermissionMode => HARNESS_MODES[h].includes(m) ? m : "default";
const session = (id: string, fields: { [K in keyof ChatSession]?: ChatSession[K] | undefined }): ChatSession =>
  ({ id, harness: "claude", projectPath: "/project", messages: [], ...fields }) as unknown as ChatSession;
const store = (...sessions: ChatSession[]) => { useChatStore.setState({ sessions: Object.fromEntries(sessions.map((e) => [e.id, e])) }); };

beforeEach(() => { store(); });

test("a discussion launches like its parent chat, with its own identity", () => {
  hegel.test((tc) => {
    const harness = tc.draw(gs.sampledFrom(HARNESSES));
    const parentMode = tc.draw(gs.sampledFrom(MODES));
    const ownMode = tc.draw(gs.sampledFrom(MODES));
    const recording = tc.draw(gs.sampledFrom<RecordingTarget | undefined>([undefined, { worktreePath: WORKTREE, branch: "ticket/branch" }]));
    const choice = {
      harness,
      selectedModelId: tc.draw(gs.sampledFrom([null, "model-a"])),
      selectedReasoningEffort: tc.draw(gs.sampledFrom([null, "high"])),
      selectedPersonality: tc.draw(gs.sampledFrom([null, "pragmatic"])),
    };
    const parent = session("main", { ...choice, permissionMode: parentMode, association: recording as ChatSession["association"] });
    const discussion = session("discussion", { ...choice, permissionMode: ownMode, discussion: { parentChatId: "main", reviewThreadId: "thread", worktreePath: WORKTREE } });
    store(parent, discussion);

    const { discussion: flag, ...launched } = sessionLaunchInput(discussion, "backend", WORKTREE);
    expect(flag).toBe(true);
    expect(launched).toEqual({ ...sessionLaunchInput(parent, "backend", WORKTREE), chat_session_id: "discussion", permission_mode: expectedMode(harness, parentMode) });
  });
});

test("a discussion follows parent permission changes and keeps its own mode if orphaned", () => {
  hegel.test((tc) => {
    const harness = tc.draw(gs.sampledFrom(HARNESSES));
    const ownMode = tc.draw(gs.sampledFrom(MODES));
    const changes = tc.draw(gs.arrays(gs.sampledFrom(MODES), { minSize: 1, maxSize: 5 }));
    const discussion = session("discussion", { harness, permissionMode: ownMode, discussion: { parentChatId: "main", reviewThreadId: "thread", worktreePath: WORKTREE } });
    for (const mode of changes) {
      store(session("main", { harness: "claude", permissionMode: mode }), discussion);
      expect(localChatTurnSettings(discussion).permission_mode).toBe(expectedMode(harness, mode));
    }
    store(discussion);
    expect(localChatTurnSettings(discussion).permission_mode).toBe(ownMode);
  });
});
