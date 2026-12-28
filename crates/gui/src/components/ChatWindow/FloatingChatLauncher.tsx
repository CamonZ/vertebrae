import {
  useAnyChatRunning,
  useChatsNeedingYou,
} from "../../hooks/useChatAttention";
import { useEffect } from "react";
import { useChatStore } from "../../stores/chatStore";
import { applyChatIntent } from "../../utils/chatVisibility";
import {
  TOGGLE_CHAT_SHORTCUT,
  ariaKeyShortcut,
  matchesExactChatShortcut,
  presentChatShortcut,
  shortcutText,
} from "./chatShortcuts";

function toggleChat() {
  applyChatIntent("toggle-side-chat");
}

/**
 * Floating launcher pill for the project chat, adapted from the design
 * reference (docs/design/lib/lib-chat.jsx `.hc-launch`). Floats bottom-right
 * at the same edge as chat, and is shown only while the panel is closed —
 * clicking it (or pressing ⌘J) opens the claude-binary project chat
 * (chatStore) in the floating-glass panel (ChatWindowManager).
 *
 * The pill itself carries no label; it shows a keyboard hint (⌘ J) the way the
 * search box shows `/`. The ⌘J listener lives here rather than in the pill
 * markup so it stays armed even while the panel is open (this component is
 * always mounted by AppShell and only its render returns null) — making the
 * shortcut a true open/close toggle.
 */
export function FloatingChatLauncher() {
  const panelOpen = useChatStore((s) => s.panelOpen);
  const needYou = useChatsNeedingYou().length;
  const running = useAnyChatRunning();
  const openTitle = `Open project chat (${shortcutText(TOGGLE_CHAT_SHORTCUT)})`;

  // Captured, so a focused control that stops key events can't swallow it.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.isComposing || !matchesExactChatShortcut(event, TOGGLE_CHAT_SHORTCUT)) return;
      event.preventDefault();
      if (!event.repeat) toggleChat();
    };
    window.addEventListener("keydown", onKeyDown, { capture: true });
    return () => { window.removeEventListener("keydown", onKeyDown, { capture: true }); };
  }, []);

  // While the panel is open it owns the bottom-right anchor; hide the pill.
  if (panelOpen) return null;

  return (
    <button
      type="button"
      className="hc-launch"
      data-testid="local-chat-launcher"
      data-running={running || undefined}
      onClick={toggleChat}
      title={
        needYou > 0
          ? `${String(needYou)} need you · ${openTitle}`
          : openTitle
      }
      aria-keyshortcuts={ariaKeyShortcut(TOGGLE_CHAT_SHORTCUT)}
      aria-label={
        needYou > 0 ? `Open project chat, ${String(needYou)} need you` : "Open project chat"
      }
    >
      <span className="ic" aria-hidden>
        <svg
          width="15"
          height="15"
          viewBox="0 0 24 24"
          fill="none"
          stroke="currentColor"
          strokeWidth="2"
        >
          <path d="M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" />
        </svg>
      </span>
      <span className="hint" aria-hidden>
        {presentChatShortcut(TOGGLE_CHAT_SHORTCUT)?.keys.map((key) => (
          <kbd key={key} className="key">{key}</kbd>
        ))}
      </span>
      {needYou > 0 && (
        <span
          className="ember"
          data-testid="local-chat-launcher-attention"
          aria-hidden
        />
      )}
    </button>
  );
}
