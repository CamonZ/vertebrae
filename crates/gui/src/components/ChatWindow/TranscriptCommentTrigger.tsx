import type { RefObject } from "react";
import { createPortal } from "react-dom";
import { commentShortcutText } from "./chatShortcuts";
import { triggerPosition, type SelectionAction } from "./transcriptSelection";

export function TranscriptCommentTrigger({
  action,
  triggerRef,
  onOpen,
  onDismiss,
}: {
  action: SelectionAction;
  triggerRef: RefObject<HTMLButtonElement | null>;
  onOpen: () => void;
  onDismiss: () => void;
}) {
  const shortcut = commentShortcutText();

  return createPortal(
    <button
      type="button"
      ref={triggerRef}
      className="chat-comment-trigger"
      data-focus-halo="surface"
      data-testid="local-chat-add-comment"
      aria-label="Add comment"
      title={`Comment on the selected text (${shortcut})`}
      aria-keyshortcuts="Meta+Enter Control+Enter"
      style={triggerPosition(action)}
      onMouseDown={(event) => {
        event.preventDefault();
      }}
      onBlur={() => {
        if (window.getSelection()?.isCollapsed) onDismiss();
      }}
      onClick={onOpen}
    >
      <svg
        aria-hidden="true"
        width="16"
        height="16"
        fill="none"
        stroke="currentColor"
        strokeLinecap="round"
        strokeLinejoin="round"
        strokeWidth={1.5}
        viewBox="0 0 24 24"
      >
        <path d="M20.5 11.5a8.5 8.5 0 0 1-8.5 8.5 8.6 8.6 0 0 1-4-.95L3 20l.95-4.55A8.5 8.5 0 1 1 20.5 11.5Z" />
        <path d="M12 8.5v6M9 11.5h6" />
      </svg>
      Comment
      <kbd className="chat-comment-kbd" aria-hidden="true">
        {shortcut}
      </kbd>
    </button>,
    document.body
  );
}
