import {
  PANE_HINTS,
  CHAT_FIND_SHORTCUT,
  FRESH_ACTIVE_SESSION,
  CONVERSATION_TAB_ACTIONS,
  CHAT_HELP_SHORTCUT,
  CHAT_SEARCH_SHORTCUT,
  CHAT_HISTORY_SHORTCUT,
  RUN_BACK_SHORTCUT,
  BACKGROUND_LIST_HINTS,
  REVIEW_HINT_GROUPS,
  DICTATE_SHORTCUT,
  DISCUSSION_LIST_HINTS,
  SIDE_COLUMN_SHORTCUTS,
  START_FRESH_SHORTCUT,
  STOP_GENERATION_SHORTCUT,
  TOGGLE_CHAT_SHORTCUT,
  TRANSCRIPT_HINTS,
  WORKSPACE_SHORTCUTS,
  presentChatShortcut,
  type ChatShortcutDefinition,
} from "./chatShortcuts";

const chatHelpKeys = presentChatShortcut(CHAT_HELP_SHORTCUT)?.keys ?? [];

function hint(shortcut: ChatShortcutDefinition) {
  return {
    keys: presentChatShortcut(shortcut)?.keys ?? [],
    label: shortcut.label,
  };
}

/** The bindings of code being reviewed, by situation, each listed once (in its first group). */
function reviewSections() {
  const listed = new Set<string>();
  return REVIEW_HINT_GROUPS.map(({ title, hints }) => ({
    title,
    shortcuts: hints
      .filter(({ keys, label }) => {
        const id = `${keys.join(" ")}\u0000${label}`;
        if (listed.has(id)) return false;
        listed.add(id);
        return true;
      })
      .map(({ keys, label, splitOnly }) => ({
        keys,
        label: splitOnly ? `${label} (split)` : label,
      })),
  }));
}

export const CHAT_SHORTCUT_SECTIONS = [
  {
    title: "Panes",
    shortcuts: PANE_HINTS.map(({ keys, label }) => ({ keys, label })),
  },
  {
    title: "Panel",
    shortcuts: [
      hint(TOGGLE_CHAT_SHORTCUT),
      hint(WORKSPACE_SHORTCUTS.toggleExpanded),
      { keys: chatHelpKeys, label: CHAT_HELP_SHORTCUT.label },
      { keys: ["⌘", "K"], label: "Commands for the focused area" },
      hint(CHAT_FIND_SHORTCUT),
      hint(CHAT_SEARCH_SHORTCUT),
      hint(CHAT_HISTORY_SHORTCUT),
      hint(RUN_BACK_SHORTCUT),
      hint(SIDE_COLUMN_SHORTCUTS.toggle),
      hint(SIDE_COLUMN_SHORTCUTS.files),
      hint(SIDE_COLUMN_SHORTCUTS.discussions),
      hint(SIDE_COLUMN_SHORTCUTS.background),
      { keys: ["← / →"], label: "Switch section (section tabs focused)" },
      { keys: ["⌥", "← / →"], label: "Resize panel" },
      { keys: ["⌥", "="], label: "Cycle panel width" },
      { keys: ["Esc"], label: "Close hints or focused panel" },
    ],
  },
  {
    title: "Transcript",
    shortcuts: TRANSCRIPT_HINTS.map(({ keys, label }) => ({ keys, label })),
  },
  ...reviewSections(),
  {
    title: "Discussions",
    shortcuts: DISCUSSION_LIST_HINTS.map(({ keys, label }) => ({
      keys,
      label,
    })),
  },
  {
    title: "Background tasks",
    shortcuts: BACKGROUND_LIST_HINTS.map(({ keys, label }) => ({
      keys,
      label,
    })),
  },
  {
    title: "Chats",
    shortcuts: [
      hint(WORKSPACE_SHORTCUTS.nextChat),
      hint(WORKSPACE_SHORTCUTS.previousChat),
      hint(WORKSPACE_SHORTCUTS.nextChatTab),
      hint(WORKSPACE_SHORTCUTS.previousChatTab),
      hint(WORKSPACE_SHORTCUTS.chatByNumber),
      hint(WORKSPACE_SHORTCUTS.nextNeedingYou),
      hint(WORKSPACE_SHORTCUTS.previousNeedingYou),
      hint(WORKSPACE_SHORTCUTS.moveChatLeft),
      hint(WORKSPACE_SHORTCUTS.moveChatRight),
      ...Object.values(CONVERSATION_TAB_ACTIONS).flatMap(({ label, shortcut }) =>
        shortcut ? [{ label, keys: shortcut.split("") }] : []
      ),
      hint(WORKSPACE_SHORTCUTS.freshChat),
      hint(WORKSPACE_SHORTCUTS.closeChat),
    ],
  },
  {
    title: "Sessions",
    shortcuts: [
      {
        keys: ["⌘", "⌥", "⇧", "[ / ]"],
        label: "Move through project chats (Enter opens)",
      },
      hint(START_FRESH_SHORTCUT),
      hint(FRESH_ACTIVE_SESSION),
      { keys: ["⌘", "⇧", "⌥", "H"], label: "History for active pane" },
      { keys: ["Enter"], label: "Send or queue during an active turn" },
      hint(STOP_GENERATION_SHORTCUT),
      {
        keys: ["⌃", "Enter"],
        label: "Steer the active turn from the composer",
      },
      { keys: ["⇧", "Enter"], label: "New line" },
      hint(DICTATE_SHORTCUT),
      { keys: ["Esc"], label: "Cancel dictation" },
    ],
  },
];

interface ChatShortcutHintsProps {
  onClose: () => void;
}

/** Modal-style keyboard-shortcuts overlay for the chat panel. */
export function ChatShortcutHints({ onClose }: ChatShortcutHintsProps) {
  return (
    <div className="hc-shortcuts-layer">
      <section
        role="dialog"
        aria-modal="true"
        aria-label="Chat keyboard shortcuts"
        className="hc-shortcuts"
      >
        <header className="hc-shortcuts-head">
          <div>
            <p className="hc-shortcuts-eyebrow">Keyboard</p>
            <h2>Chat shortcuts</h2>
          </div>
          <button
            type="button"
            className="hc-ctrl"
            onClick={onClose}
            title="Close keyboard shortcuts"
            aria-label="Close keyboard shortcuts"
          >
            <svg
              className="h-3.5 w-3.5"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
            >
              <path
                strokeLinecap="round"
                strokeLinejoin="round"
                strokeWidth={2}
                d="M6 18L18 6M6 6l12 12"
              />
            </svg>
          </button>
        </header>
        <div className="hc-shortcuts-body">
          {CHAT_SHORTCUT_SECTIONS.map((section) => (
            <section key={section.title} className="hc-shortcuts-section">
              <h3>{section.title}</h3>
              <dl>
                {section.shortcuts.map((shortcut) => (
                  <div key={`${section.title}:${shortcut.label}`}>
                    <dt>
                      {shortcut.keys.map((key, index) => (
                        <kbd key={`${key}:${String(index)}`}>{key}</kbd>
                      ))}
                    </dt>
                    <dd>{shortcut.label}</dd>
                  </div>
                ))}
              </dl>
            </section>
          ))}
        </div>
      </section>
    </div>
  );
}
