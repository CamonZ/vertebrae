import { beforeEach, test, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { LocalChatHarnessKind, PermissionMode } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import type { ChatSession } from "../stores/chatStore";
import { sessionLaunchInput } from "./localChatLaunch";
import { localChatTurnSettings } from "./useLocalChat";

interface RecordingTarget {
  worktreePath: string | null;
  branch: string | null;
}

vi.mock("./useChatAssociation", async (importOriginal) => ({
  ...(await importOriginal<typeof import("./useChatAssociation")>()),
  associationRecordingTarget: (association: unknown) =>
    (association as RecordingTarget | undefined) ?? {
      worktreePath: null,
      branch: null,
    },
}));

const MODES: PermissionMode[] = [
  "acceptEdits",
  "auto",
  "bypassPermissions",
  "default",
  "dontAsk",
  "plan",
];

const HARNESS_MODES: Record<LocalChatHarnessKind, readonly PermissionMode[]> = {
  claude: MODES,
  acp: MODES,
  codex: ["default", "auto", "bypassPermissions"],
};

const HARNESSES: LocalChatHarnessKind[] = ["claude", "codex", "acp"];

const WORKTREE = "/project-worktree";

function check(condition: boolean, message: string): void {
  if (!condition) throw new Error(message);
}

function expectedMode(
  harness: LocalChatHarnessKind,
  parentMode: PermissionMode
): PermissionMode {
  return HARNESS_MODES[harness].includes(parentMode) ? parentMode : "default";
}

function session(
  id: string,
  fields: { [K in keyof ChatSession]?: ChatSession[K] | undefined }
): ChatSession {
  return {
    id,
    harness: "claude",
    projectPath: "/project",
    messages: [],
    ...fields,
  } as unknown as ChatSession;
}

function store(...sessions: ChatSession[]) {
  useChatStore.setState({
    sessions: Object.fromEntries(sessions.map((entry) => [entry.id, entry])),
  });
}

beforeEach(() => {
  store();
});

test("a discussion launches like its parent chat, with its own identity", () => {
  hegel.test((tc) => {
    const harness = tc.draw(gs.sampledFrom(HARNESSES));
    const parentMode = tc.draw(gs.sampledFrom(MODES));
    const ownMode = tc.draw(gs.sampledFrom(MODES));
    const recording = tc.draw(
      gs.sampledFrom<RecordingTarget | undefined>([
        undefined,
        { worktreePath: WORKTREE, branch: "ticket/branch" },
      ])
    );
    const choice = {
      harness,
      selectedModelId: tc.draw(gs.sampledFrom([null, "model-a"])),
      selectedReasoningEffort: tc.draw(gs.sampledFrom([null, "high"])),
      selectedPersonality: tc.draw(gs.sampledFrom([null, "pragmatic"])),
    };

    const parent = session("main", {
      ...choice,
      permissionMode: parentMode,
      association: recording as ChatSession["association"],
    });
    const discussion = session("discussion", {
      ...choice,
      permissionMode: ownMode,
      discussion: {
        parentChatId: "main",
        reviewThreadId: "thread",
        worktreePath: WORKTREE,
      },
    });
    store(parent, discussion);

    const { discussion: flag, ...launched } = sessionLaunchInput(
      discussion,
      "backend",
      WORKTREE
    );
    const expected = {
      ...sessionLaunchInput(parent, "backend", WORKTREE),
      chat_session_id: "discussion",
      permission_mode: expectedMode(harness, parentMode),
    };

    check(flag === true, "a discussion launch is marked as one");
    check(
      JSON.stringify(launched) === JSON.stringify(expected),
      `discussion launch ${JSON.stringify(launched)} differs from its parent's ${JSON.stringify(expected)}`
    );
  });
});

test("a discussion's turns follow its parent chat's permission mode as it changes", () => {
  hegel.test((tc) => {
    const harness = tc.draw(gs.sampledFrom(HARNESSES));
    const changes = tc.draw(
      gs.arrays(gs.sampledFrom(MODES), { minSize: 1, maxSize: 5 })
    );

    const discussion = session("discussion", {
      harness,
      permissionMode: tc.draw(gs.sampledFrom(MODES)),
      discussion: {
        parentChatId: "main",
        reviewThreadId: "thread",
        worktreePath: WORKTREE,
      },
    });

    for (const mode of changes) {
      store(
        session("main", { harness: "claude", permissionMode: mode }),
        discussion
      );

      const { permission_mode } = localChatTurnSettings(discussion);

      check(
        permission_mode === expectedMode(harness, mode),
        `turn used ${String(permission_mode)} after the parent chose ${mode}`
      );
    }
  });
});

test("a discussion whose parent chat is gone keeps its own permission mode", () => {
  hegel.test((tc) => {
    const harness = tc.draw(gs.sampledFrom(HARNESSES));
    const ownMode = tc.draw(gs.sampledFrom(MODES));
    const discussion = session("discussion", {
      harness,
      permissionMode: ownMode,
      discussion: {
        parentChatId: "closed",
        reviewThreadId: "thread",
        worktreePath: WORKTREE,
      },
    });
    store(discussion);

    check(
      localChatTurnSettings(discussion).permission_mode === ownMode,
      "an orphaned discussion lost its own mode"
    );
  });
});
