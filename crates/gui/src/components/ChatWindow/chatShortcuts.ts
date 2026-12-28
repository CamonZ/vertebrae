export type ChatShortcutModifier = "ctrl" | "meta" | "alt" | "shift";

export interface ChatShortcutDefinition {
  readonly modifiers: readonly ChatShortcutModifier[];
  readonly keys: readonly string[];
  readonly codes?: readonly string[];
  readonly displayKey: string;
  readonly label: string;
}

const def = (
  modifiers: readonly ChatShortcutModifier[],
  keys: readonly string[],
  displayKey: string,
  label: string,
  codes?: readonly string[]
): ChatShortcutDefinition => ({ modifiers, keys, displayKey, label, ...(codes ? { codes } : {}) });

export const CHAT_HELP_SHORTCUT = def(["meta", "shift"], ["?", "/"], "/", "Show keyboard shortcuts");

type ShortcutEvent = Pick<KeyboardEvent, "metaKey" | "shiftKey" | "key"> &
  Partial<Pick<KeyboardEvent, "altKey" | "ctrlKey" | "code">>;

const modifierState = (event: ShortcutEvent): Record<ChatShortcutModifier, boolean> => ({
  ctrl: event.ctrlKey ?? false,
  meta: event.metaKey,
  alt: event.altKey ?? false,
  shift: event.shiftKey,
});

export function matchesChatShortcut(event: ShortcutEvent, shortcut: ChatShortcutDefinition): boolean {
  const state = modifierState(event);
  return shortcut.modifiers.every((m) => state[m]) && shortcut.keys.includes(event.key);
}

export function matchesExactChatShortcut(event: ShortcutEvent, shortcut: ChatShortcutDefinition): boolean {
  const state = modifierState(event);
  const modifiersMatch = (Object.keys(state) as ChatShortcutModifier[]).every(
    (m) => state[m] === shortcut.modifiers.includes(m)
  );
  if (!modifiersMatch) return false;
  return Boolean(event.code && shortcut.codes?.includes(event.code)) || shortcut.keys.includes(event.key);
}

const isApplePlatform = (platform: string) => /Mac|iPhone|iPad|iPod/.test(platform);
const currentPlatform = () => (typeof navigator === "undefined" ? "" : navigator.platform);

export const commentShortcutText = (platform = currentPlatform()): string =>
  isApplePlatform(platform) ? "⌘↵" : "Ctrl+Enter";

const ACCESSIBLE_KEYS: Record<string, string> = { "/": "slash", "?": "question mark" };
const APPLE_MODS: Record<ChatShortcutModifier, string> = { ctrl: "⌃", meta: "⌘", alt: "⌥", shift: "⇧" };
const OTHER_MODS: Record<ChatShortcutModifier, string> = { ctrl: "Ctrl", meta: "Meta", alt: "Alt", shift: "Shift" };
const APPLE_ARIA: Record<ChatShortcutModifier, string> = { ctrl: "Control", meta: "Command", alt: "Option", shift: "Shift" };
const ARIA_MODIFIER: Record<ChatShortcutModifier, string> = { ctrl: "Control", meta: "Meta", alt: "Alt", shift: "Shift" };

export interface ChatShortcutPresentation {
  keys: readonly string[];
  ariaLabel: string;
}

export function presentChatShortcut(
  shortcut: ChatShortcutDefinition | null | undefined,
  platform = currentPlatform()
): ChatShortcutPresentation | null {
  if (!shortcut || shortcut.modifiers.length === 0 || !shortcut.displayKey) return null;
  const apple = isApplePlatform(platform);
  const modLabels = apple ? APPLE_MODS : OTHER_MODS;
  const ariaMods = apple ? APPLE_ARIA : ARIA_MODIFIER;
  return {
    keys: [...shortcut.modifiers.map((m) => modLabels[m]), shortcut.displayKey],
    ariaLabel: [
      ...shortcut.modifiers.map((m) => ariaMods[m]),
      ACCESSIBLE_KEYS[shortcut.displayKey] ?? shortcut.displayKey,
    ].join(" "),
  };
}

export const CONVERSATION_TAB_ACTIONS = {
  open: { label: "New conversation", shortcut: isApplePlatform(currentPlatform()) ? "⌘N" : undefined },
  close: { label: "Close tab", shortcut: isApplePlatform(currentPlatform()) ? "⌘W" : undefined },
} as const;

export const FRESH_ACTIVE_SESSION = def(
  ["alt", "shift"], ["n", "N"], "N", "Fresh chat in current project (active pane)", ["KeyN"]
);

export const PANE_SHORTCUT = def(
  ["meta", "alt"],
  ["ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"],
  "← ↑ ↓ →",
  "Move to the pane in that direction"
);
export const CHAT_HISTORY_SHORTCUT = def(["meta"], ["b", "B"], "B", "Show or hide chat history", ["KeyB"]);
export const CHAT_FIND_SHORTCUT = def(["meta"], ["f", "F"], "F", "Find in conversation", ["KeyF"]);
export const CHAT_SEARCH_SHORTCUT = def(["meta", "shift"], ["f", "F"], "F", "Search chats", ["KeyF"]);
export const STOP_GENERATION_SHORTCUT = def(["meta"], ["."], ".", "Stop generation", ["Period"]);

const BACKSLASH = { keys: ["\\", "|"], codes: ["Backslash"], displayKey: "\\" } as const;
const DIGITS = [1, 2, 3, 4, 5, 6, 7, 8, 9];

export const WORKSPACE_SHORTCUTS = {
  toggleExpanded: { modifiers: ["meta"], ...BACKSLASH, label: "Expand or collapse chat workspace" },
  nextChat: def(["ctrl"], ["Tab"], "Tab", "Next chat"),
  previousChat: def(["ctrl", "shift"], ["Tab"], "Tab", "Previous chat"),
  nextChatTab: def(["meta", "shift"], ["]", "}"], "]", "Next chat tab", ["BracketRight"]),
  previousChatTab: def(["meta", "shift"], ["[", "{"], "[", "Previous chat tab", ["BracketLeft"]),
  chatByNumber: def(["meta", "alt"], DIGITS.map(String), "1–9", "Go to chat N (9: last)", DIGITS.map((d) => `Digit${String(d)}`)),
  nextNeedingYou: def(["meta", "alt"], ["j", "J"], "J", "Next chat needing you", ["KeyJ"]),
  previousNeedingYou: def(["meta", "alt", "shift"], ["j", "J"], "J", "Previous chat needing you", ["KeyJ"]),
  moveChatLeft: def(["meta", "alt", "shift"], ["ArrowLeft"], "←", "Move chat left"),
  moveChatRight: def(["meta", "alt", "shift"], ["ArrowRight"], "→", "Move chat right"),
  freshChat: { modifiers: ["meta", "alt"], ...BACKSLASH, label: "New chat after the active one" },
  closeChat: { modifiers: ["meta", "alt", "shift"], ...BACKSLASH, label: "Close chat" },
} as const satisfies Record<string, ChatShortcutDefinition>;

export type WorkspaceShortcutId = keyof typeof WORKSPACE_SHORTCUTS;

export const PANEL_WIDE_SHORTCUT: ChatShortcutDefinition = {
  modifiers: ["meta", "shift"],
  ...BACKSLASH,
  label: "Widen or restore the side panel",
};

export const DRAFT_CREATE_SHORTCUT = def(["meta"], ["Enter"], "↵", "Create the record");

export const ARTIFACT_SAVE_SHORTCUT = def(["meta"], ["s", "S"], "S", "Save the artifact", ["KeyS"]);

export const SIDE_COLUMN_SHORTCUTS = {
  toggle: def(["meta", "shift"], ["b", "B"], "B", "Show or hide the side column", ["KeyB"]),
  changes: def(["ctrl", "meta"], ["1"], "1", "Show or hide Changes", ["Digit1"]),
  discussions: def(["ctrl", "meta"], ["2"], "2", "Show or hide Discussions", ["Digit2"]),
  background: def(["ctrl", "meta"], ["3"], "3", "Show or hide Background tasks", ["Digit3"]),
} as const satisfies Record<string, ChatShortcutDefinition>;

export type SideColumnShortcutId = keyof typeof SIDE_COLUMN_SHORTCUTS;

export function shortcutTooltip(label: string, shortcut: ChatShortcutDefinition): string {
  const keys = shortcutText(shortcut);
  return keys ? `${label} · ${keys}` : label;
}

export const CHANGES_COMMANDS = {
  showPrChanges: "Show PR changes",
  showWorktreeChanges: "Show worktree changes",
  base: "Choose base",
  target: "Choose compare target",
  files: "Show file list",
  hideFiles: "Hide file list",
  diff: "Open full diff",
  file: "Open full file",
  external: "Open in external editor",
  unified: "Unified diff",
  split: "Split diff",
  walk: "Walk changes hunk by hunk",
  lineDiff: "Read changes as one diff",
  refresh: "Refresh changes",
  showChecks: "Show PR checks",
  hideChecks: "Hide PR checks",
  refreshPr: "Refresh PR",
  openPr: "Open PR on GitHub",
  linkPr: "Link PR…",
  unlinkPr: "Unlink PR (local only)",
  showReview: "Show review threads",
  hideReview: "Hide review threads",
  nextThread: "Next GitHub thread",
  previousThread: "Previous GitHub thread",
} as const;

export const CHANGES_VIEWED_KEY = "v";

export const CHANGED_FILE_LIST_KEYS = {
  keys: ["↑", "↓"],
  label: "Browse file list",
  directions: { ArrowUp: -1, ArrowDown: 1 },
} as const;

export const COMPARISON_KEYS = [
  { keys: ["Type", "⌫"], label: "Filter options" },
  { keys: ["↑", "↓", "Home", "End"], label: "Navigate options" },
  { keys: ["↵"], label: "Select option" },
  { keys: ["Esc"], label: "Close picker" },
];

export const DIFF_COPY_SHORTCUT = def(["meta"], ["c", "C"], "C", "Copy selected code");
export const DIFF_COMPOSER_SUBMIT_SHORTCUT = def(["meta"], ["Enter"], "↵", "Create inline discussion");
export const DIFF_COMPOSER_SEND_SHORTCUT = def(["meta", "shift"], ["Enter"], "↵", "Send to main chat");
export const DIFF_COMPOSER_GITHUB_SHORTCUT = def(["meta", "alt"], ["Enter"], "↵", "Comment on GitHub");
export const DIFF_COMMENT_KEYS = ["c", "Enter"] as const;
export const DISCUSSION_OPEN_KEY = "o";
export const CHANGES_REVIEW_KEY = "r";
export const CHANGES_THREAD_STEP_CODES: Readonly<Partial<Record<string, -1 | 1>>> = {
  BracketLeft: -1,
  BracketRight: 1,
};
export const GITHUB_THREAD_DISCUSS_KEY = "c";
export const DISCUSSION_ASK_SHORTCUT = def(["meta"], ["Enter"], "↵", "Ask follow-up");
export const DISCUSSION_SEND_SHORTCUT = def(["meta", "shift"], ["Enter"], "↵", "Send to main chat");
/** In a review, which has no main chat to send to. */
export const DISCUSSION_EDIT_SHORTCUT = def(["meta", "shift"], ["Enter"], "↵", "Edit code");
export const DISCUSSION_COLLAPSE_SHORTCUT = def(["meta", "shift"], ["e", "E"], "E", "Collapse or expand earlier turns");
export const TRANSCRIPT_COMMENT_SHORTCUT = def(["meta"], ["Enter"], "↵", "Comment on selection (assistant text)");

export const shortcutText = (shortcut: ChatShortcutDefinition): string =>
  presentChatShortcut(shortcut)?.keys.join("") ?? "";

export const ariaKeyShortcut = (shortcut: ChatShortcutDefinition): string =>
  [...shortcut.modifiers.map((m) => ARIA_MODIFIER[m]), shortcut.displayKey].join("+");

export interface KeyHint {
  keys: readonly string[];
  label: string;
  splitOnly?: boolean;
}

export const CHANGES_UNVIEW_HINT: KeyHint = { keys: ["⇧", "V"], label: "Unmark last viewed file" };

const modifierKeys = (shortcut: ChatShortcutDefinition) => presentChatShortcut(shortcut)?.keys ?? [];
const hintOf = (shortcut: ChatShortcutDefinition, label = shortcut.label): KeyHint => ({
  keys: modifierKeys(shortcut),
  label,
});

export const CHANGES_FILE_JUMP_KEYS = {
  previous: { keys: ["⌥", "⇧", "↑"], label: "Previous file" },
  next: { keys: ["⌥", "⇧", "↓"], label: "Next file" },
} as const satisfies Record<string, KeyHint>;

const FILE_JUMP_HINTS: KeyHint[] = [CHANGES_FILE_JUMP_KEYS.previous, CHANGES_FILE_JUMP_KEYS.next];
const PALETTE_HINTS: KeyHint[] = [
  { keys: ["/"], label: "Find file" },
  { keys: ["⌘", "K"], label: "Changes commands" },
];
const RESIZE_HINTS: KeyHint[] = [
  { keys: ["⌥", "← / →"], label: "Resize panel" },
  { keys: ["⌥", "="], label: "Cycle panel width" },
];
const THREAD_STEP_HINT: KeyHint = { keys: ["[ / ]"], label: "Previous / next GitHub thread" };

export const CHANGES_HINT_GROUPS: readonly { title: string; hints: readonly KeyHint[] }[] = [
  {
    title: "Changes",
    hints: [
      hintOf(PANE_SHORTCUT),
      ...FILE_JUMP_HINTS,
      ...PALETTE_HINTS,
      { keys: ["↓"], label: "Line cursor (from a file heading)" },
      { keys: [CHANGES_VIEWED_KEY], label: "Mark file viewed" },
      CHANGES_UNVIEW_HINT,
      { keys: [CHANGES_REVIEW_KEY], label: "Show or hide review threads" },
      THREAD_STEP_HINT,
      ...RESIZE_HINTS,
    ],
  },
  {
    title: "Changes · hunk walk",
    hints: [
      { keys: ["⌥", "↑ / ↓"], label: "Previous / next hunk" },
      ...FILE_JUMP_HINTS,
      { keys: [CHANGES_VIEWED_KEY], label: "Mark hunk reviewed, go to next" },
      THREAD_STEP_HINT,
    ],
  },
  {
    title: "Changes · file list",
    hints: [
      { keys: CHANGED_FILE_LIST_KEYS.keys, label: CHANGED_FILE_LIST_KEYS.label },
      { keys: ["↵"], label: "Show file" },
      ...FILE_JUMP_HINTS,
      ...PALETTE_HINTS,
    ],
  },
  { title: "Changes · base and compare pickers", hints: COMPARISON_KEYS },
  {
    title: "Changes · line cursor",
    hints: [
      { keys: ["↑", "↓"], label: "Move line cursor" },
      { keys: ["⇧", "↑ / ↓"], label: "Extend selection" },
      { keys: ["⌥", "↑ / ↓"], label: "Previous / next hunk or comment" },
      ...FILE_JUMP_HINTS,
      { keys: ["←", "→"], label: "Switch side", splitOnly: true },
      { keys: ["← / →"], label: "Past the edge: chat / next area" },
      hintOf(DIFF_COPY_SHORTCUT),
      { keys: ["c / ↵"], label: "Discuss selection" },
      { keys: [DISCUSSION_OPEN_KEY], label: "Open discussion or GitHub thread at line" },
      THREAD_STEP_HINT,
      hintOf(DISCUSSION_COLLAPSE_SHORTCUT, "Collapse or expand the discussion at line"),
      { keys: [CHANGES_VIEWED_KEY], label: "Mark file viewed, go to next" },
      CHANGES_UNVIEW_HINT,
      ...PALETTE_HINTS,
      { keys: ["Esc"], label: "Single line / back to chat" },
    ],
  },
  {
    title: "Changes · GitHub thread",
    hints: [
      THREAD_STEP_HINT,
      { keys: [GITHUB_THREAD_DISCUSS_KEY], label: "Discuss inline" },
      hintOf(DIFF_COMPOSER_SEND_SHORTCUT),
      { keys: ["Esc"], label: "Close thread" },
    ],
  },
  {
    title: "Changes · unchanged lines",
    hints: [
      { keys: ["↑", "↓"], label: "Move line cursor" },
      { keys: ["↵"], label: "Expand toward where you came from" },
      { keys: ["⌥", "↵"], label: "Expand the other way" },
      { keys: ["⌥", "↑ / ↓"], label: "Previous / next hunk or comment" },
      ...FILE_JUMP_HINTS,
      { keys: [CHANGES_VIEWED_KEY], label: "Mark file viewed, go to next" },
      CHANGES_UNVIEW_HINT,
      { keys: ["Esc"], label: "Back to chat" },
    ],
  },
  {
    title: "Changes · comment box",
    hints: [
      hintOf(DIFF_COMPOSER_SUBMIT_SHORTCUT),
      hintOf(DIFF_COMPOSER_SEND_SHORTCUT),
      hintOf(DIFF_COMPOSER_GITHUB_SHORTCUT, "Comment on GitHub (linked PR)"),
      { keys: ["Esc"], label: "Cancel and return to line" },
    ],
  },
  {
    title: "Changes · inline discussion",
    hints: [
      { keys: ["↵"], label: "Open discussion (on its marker)" },
      hintOf(DISCUSSION_ASK_SHORTCUT),
      hintOf(DISCUSSION_SEND_SHORTCUT),
      hintOf(DISCUSSION_COLLAPSE_SHORTCUT),
      { keys: ["↵"], label: "Show all turns (on “▸ N earlier turns”)" },
      { keys: ["Esc"], label: "Close and return to line" },
    ],
  },
];

export const DISCUSSION_LIST_KEYS = {
  move: { keys: ["↑", "↓"], label: "Previous / next discussion" },
  reply: { keys: ["↵"], label: "Open and reply" },
  showCode: { keys: [DISCUSSION_OPEN_KEY], label: "Show its code in Changes" },
  copy: hintOf(DIFF_COPY_SHORTCUT, "Copy original code"),
  fold: { keys: ["← / →"], label: "Fold / unfold earlier turns" },
} as const satisfies Record<string, KeyHint>;

export const DISCUSSION_LIST_HINTS: readonly KeyHint[] = Object.values(DISCUSSION_LIST_KEYS);

export const BACKGROUND_LIST_KEYS = {
  move: { keys: ["↑", "↓"], label: "Previous / next task" },
  output: { keys: ["↵"], label: "Show or hide output" },
  copy: hintOf(DIFF_COPY_SHORTCUT, "Copy command"),
} as const satisfies Record<string, KeyHint>;

export const BACKGROUND_LIST_HINTS: readonly KeyHint[] = Object.values(BACKGROUND_LIST_KEYS);

export const keyHintText = (hint: Pick<KeyHint, "keys">): string => hint.keys.join("");

export const TRANSCRIPT_HINTS: readonly KeyHint[] = [
  { keys: ["← / →"], label: "Move by character" },
  { keys: ["↑ / ↓"], label: "Move by line" },
  { keys: ["⌥", "← / →"], label: "Move by word" },
  { keys: ["⌥", "↑ / ↓"], label: "Move by paragraph" },
  { keys: ["⌘", "← / →"], label: "Start / end of line" },
  { keys: ["⌘", "↑ / ↓"], label: "Start / end of message" },
  { keys: ["⇧"], label: "With any move: select as the caret moves" },
  hintOf(DIFF_COPY_SHORTCUT, "Copy selection"),
  hintOf(TRANSCRIPT_COMMENT_SHORTCUT),
  { keys: ["Esc"], label: "Clear selection / back to input" },
];

export const PANE_HINTS: readonly KeyHint[] = [
  hintOf(PANE_SHORTCUT),
  { keys: ["↑ / ↓"], label: "Move through a list" },
  { keys: ["Home / End"], label: "First / last row" },
  { keys: ["↵"], label: "Open the row" },
  { keys: ["← / →"], label: "Collapse / expand the row" },
];
