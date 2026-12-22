import { withBuiltinProviders } from "../../test/localChatCatalog";
import { getComposerPicker } from "../../test/composerControls";
import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { useState } from "react";
import { ChatComposer } from "./ChatComposer";
import type { ChatSession } from "../../stores/chatStore";
import type { LocalChatHarnessCatalog, LocalChatHarnessInfo } from "../../bindings";
import type { PendingComment, PendingDiffComment, PendingTextComment } from "./assistantTextComments";
import { startPaneFocus } from "../../panes/paneFocus";
import { chooseDropdownValue } from "../../test/dropdown";

function createSession(overrides: Partial<ChatSession> = {}): ChatSession {
  return {
    id: "test-session",
    label: "Test Chat",
    messages: [],
    status: "open",
    harness: "claude",
    backendSessionId: null,
    providerResumeId: null,
    permissionMode: "default",
    selectedModelId: null,
    selectedReasoningEffort: null,
    ...overrides,
  };
}

const CLAUDE_INFO: LocalChatHarnessInfo = {
  harness: "claude", label: "Claude", available: true, unavailable_reason: null,
  default_model_id: "sonnet", default_reasoning_effort: null, reasoning_efforts: [], supports_resume: true,
  models: [
    { id: "sonnet", label: "Sonnet", supported_reasoning_effort_ids: null },
    { id: "opus", label: "Opus", supported_reasoning_effort_ids: null },
  ],
};

const CODEX_INFO: LocalChatHarnessInfo = {
  harness: "codex", label: "Codex", available: false, unavailable_reason: "Not installed",
  default_model_id: null, default_reasoning_effort: null, reasoning_efforts: [], supports_resume: true,
  models: [],
};

const CATALOG: LocalChatHarnessCatalog = withBuiltinProviders({
  default_harness: "claude",
  harnesses: [CLAUDE_INFO, CODEX_INFO],
});

function builtinProvider(index: number) {
  const provider = CATALOG.providers.at(index);
  if (!provider) throw new Error("Missing built-in composer provider");
  return provider;
}

const anthropic = builtinProvider(0);
const codex = builtinProvider(1);

function defaultProps(overrides: Record<string, unknown> = {}) {
  return {
    session: createSession(),
    inputValue: "",
    setInputValue: vi.fn(),
    inputRef: { current: null },
    harnessCatalog: CATALOG,
    visibleHarness: CLAUDE_INFO,
    providerOptions: [{ provider: anthropic, info: CLAUDE_INFO }],
    selectedProviderId: "anthropic",
    supportedModelIds: new Set(["sonnet", "opus"]),
    supportedReasoningEffortIds: new Set<string>(),
    speedTiers: [],
    supportedSpeedTierIds: new Set<string>(),
    isBusy: false,
    isActive: false,
    lockedHarness: false,
    hasResume: false,
    hasAvailableHarness: true,
    canUseComposer: true,
    canSendMessage: false,
    shouldStartOrResume: true,
    submitLabel: "Start session",
    composerPlaceholder: "Type a message...",
    ctxPct: 0,
    ctxColor: "var(--color-ok)",
    usage: null,
    onSend: vi.fn(),
    onStartSession: vi.fn(),
    onHarnessChange: vi.fn(),
    onModelChange: vi.fn(),
    onReasoningEffortChange: vi.fn(),
    onSpeedTierChange: vi.fn(),
    onPermissionModeChange: vi.fn(),
    ...overrides,
  };
}

function renderChatComposer(overrides?: Record<string, unknown>) {
  return render(<ChatComposer {...defaultProps(overrides)} />);
}

const pendingComment: PendingTextComment = {
  kind: "text", id: "comment-1", responseId: "response-1", itemId: "item-1",
  quote: "Please update this parser.", contextBefore: "First, ", contextAfter: " Then rerun tests.",
  body: "Explain which parser.",
};

const diffComment: PendingDiffComment = {
  kind: "diff", id: "diff-1", body: "Why was this removed?",
  home: { kind: "tool_call", toolUseId: "tool-1", toolName: "Edit" },
  path: "src/a.ts", side: "old", startLine: 4, endLine: 5,
  hunk: "@@ -3,3 +3,1 @@\n ctx\n-a\n-b", outdated: true,
};

describe("ChatComposer", () => {
  it("summarises context usage on the ring, opens popover, and closes on Escape restoring focus", () => {
    renderChatComposer({ ctxPct: 50, usage: { used: 100_000, max: 200_000 }, threadTotalTokens: 900 });
    const ring = screen.getByTestId("chat-context-ring");
    expect(ring).toHaveAccessibleName("Context 50% · 100k of 200k tokens");

    fireEvent.click(ring);
    const popover = screen.getByRole("dialog", { name: "Context usage" });
    expect(popover).toHaveTextContent("100,000 / 200,000");

    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByTestId("chat-context-popover")).not.toBeInTheDocument();
    expect(ring).toHaveFocus();
  });

  it("fires provider, model, and permission mode change callbacks", () => {
    const onHarnessChange = vi.fn<(event: React.ChangeEvent<HTMLSelectElement>) => void>();
    const onModelChange = vi.fn<(event: React.ChangeEvent<HTMLSelectElement>) => void>();
    const onPermissionModeChange = vi.fn();
    renderChatComposer({
      onHarnessChange,
      onModelChange,
      onPermissionModeChange,
      providerOptions: [
        { provider: anthropic, info: CLAUDE_INFO },
        { provider: codex, info: { ...CODEX_INFO, available: true } },
      ],
    });

    chooseDropdownValue(getComposerPicker("local-chat-provider-picker"), codex.id);
    expect(onHarnessChange.mock.calls.at(0)?.[0].target.value).toBe(codex.id);

    chooseDropdownValue(getComposerPicker("local-chat-model-picker"), "opus");
    expect(onModelChange.mock.calls.at(0)?.[0].target.value).toBe("opus");

    chooseDropdownValue(screen.getByTestId("local-chat-permission-mode-picker"), "plan");
    expect(onPermissionModeChange).toHaveBeenCalledWith("plan");
  });

  it.each(["isBusy", "isActive", "lockedHarness"])("disables provider picker when %s", (flag) => {
    renderChatComposer({ [flag]: true });
    expect(getComposerPicker("local-chat-provider-picker")).toBeDisabled();
  });

  it("offers provider choice without model or permission overrides for ACP", () => {
    renderChatComposer({
      session: createSession({ harness: "acp" }),
      visibleHarness: { ...CLAUDE_INFO, harness: "acp", label: "ACP agent", models: [], default_model_id: null, permission_modes: [] },
    });
    expect(getComposerPicker("local-chat-provider-picker")).toBeVisible();
    expect(screen.queryByTestId("local-chat-model-picker")).not.toBeInTheDocument();
    expect(screen.queryByTestId("local-chat-permission-mode-picker")).not.toBeInTheDocument();
  });

  it.each([
    { name: "text comment", comment: pendingComment, expectedId: "comment-1" },
    { name: "diff comment", comment: diffComment, expectedId: "diff-1" },
  ])("edits and removes a queued $name from its chip", ({ comment, expectedId }) => {
    const onUpdateComment = vi.fn();
    const onRemoveComment = vi.fn();
    renderChatComposer({ pendingComments: [comment], onUpdateComment, onRemoveComment });

    fireEvent.mouseEnter(screen.getByTestId("local-chat-pending-comment"));
    fireEvent.click(screen.getByRole("button", { name: "Edit comment 1" }));
    fireEvent.change(screen.getByTestId("local-chat-comment-editor"), { target: { value: "Updated note." } });
    fireEvent.click(screen.getByTestId("local-chat-save-edited-comment"));
    expect(onUpdateComment).toHaveBeenCalledWith(expectedId, "Updated note.");

    fireEvent.click(screen.getByRole("button", { name: "Remove comment 1" }));
    expect(onRemoveComment).toHaveBeenCalledWith(expectedId);
  });

  it("sends queued comments by themselves as a quoted plain-text reply", () => {
    const onSend = vi.fn(() => true);
    renderChatComposer({
      pendingComments: [pendingComment], canSendMessage: true, isActive: true, submitLabel: "Send message", onSend,
    });
    fireEvent.click(screen.getByRole("button", { name: "Send message" }));
    expect(onSend).toHaveBeenCalledWith(
      expect.stringContaining("> First, **Please update this parser.** Then rerun tests.")
    );
  });

  it("navigates staged comment chips with ⌘⌥↑, arrows/Home/End, Escape and ⌘⌥↓", () => {
    const comments: PendingComment[] = [
      { ...pendingComment, id: "c1" },
      { ...pendingComment, id: "c2", quote: "second" },
      { ...pendingComment, id: "c3", quote: "third" },
    ];
    function Harness() {
      const [pending, setPending] = useState(comments);
      return (
        <ChatComposer
          {...defaultProps({
            pendingComments: pending,
            onRemoveComment: (id: string) => { setPending((cur) => cur.filter((c) => c.id !== id)); },
            onUpdateComment: vi.fn(),
          })}
        />
      );
    }
    const stopPaneFocus = startPaneFocus();
    render(<Harness />);
    const chip = (n: number) => screen.getByTestId(`local-chat-comment-icon-${String(n)}`);
    const input = () => screen.getByTestId("local-chat-composer");

    input().focus();
    fireEvent.keyDown(input(), { key: "ArrowUp" });
    expect(input()).toHaveFocus();

    fireEvent.keyDown(input(), { key: "ArrowUp", metaKey: true, altKey: true });
    expect(chip(3)).toHaveFocus();
    fireEvent.keyDown(chip(3), { key: "ArrowLeft" });
    expect(chip(2)).toHaveFocus();
    fireEvent.keyDown(chip(2), { key: "Home" });
    expect(chip(1)).toHaveFocus();
    fireEvent.keyDown(chip(1), { key: "End" });
    expect(chip(3)).toHaveFocus();

    fireEvent.keyDown(chip(3), { key: "Escape" });
    expect(screen.queryByTestId("local-chat-comment-popover")).toBeNull();

    fireEvent.keyDown(chip(3), { key: "ArrowDown", metaKey: true, altKey: true });
    expect(input()).toHaveFocus();
    stopPaneFocus();
  });
});
