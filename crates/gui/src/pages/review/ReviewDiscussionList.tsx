import { useContext, useRef, type KeyboardEvent } from "react";
import { MiniThread } from "../../components/ChatWindow/SelectionDiscussionThread";
import {
  anchorNotice,
  selectionLabel,
  type CodeSelection,
  type SelectionThread,
} from "../../components/ChatWindow/selectionDiscussions";
import { SelectionDiscussionContext } from "../../components/ChatWindow/selectionDiscussionState";
import { moveRow, rowMoveOf } from "../../panes/rows";

const ROW = "data-review-discussion";

const inPlace = ({ status }: SelectionThread) => status.kind === "inline";

function focusRow(id: string) {
  // The card is gone on the next render, and the focus with it.
  requestAnimationFrame(() => {
    document
      .querySelector<HTMLElement>(`[${ROW}="${CSS.escape(id)}"]`)
      ?.focus();
  });
}

/** Every discussion of the review, those whose code is gone included. */
export function ReviewDiscussionList({
  onShow,
}: {
  /** Show the lines of a discussion that the diff has. */
  onShow: (anchor: CodeSelection) => void;
}) {
  const discussion = useContext(SelectionDiscussionContext);
  const list = useRef<HTMLElement>(null);
  if (!discussion) return null;
  const { threads, activeId, anchorError, reopen } = discussion;

  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    const move = rowMoveOf(event);
    if (!move || !list.current) return;
    event.preventDefault();
    moveRow(list.current, `[${ROW}]`, event.target as HTMLElement, move);
  };

  return (
    <nav
      ref={list}
      aria-label="Discussions"
      className="review-discussions"
      onKeyDown={onKeyDown}
    >
      <h2>
        Discussions
        {threads.length > 0 && (
          <span className="changes-files-count">{threads.length}</span>
        )}
      </h2>
      {anchorError && <p role="alert">{anchorError}</p>}
      {threads.length === 0 ? (
        <p>
          <kbd>c</kbd> picks a line, <kbd>c</kbd> again asks about it.
        </p>
      ) : (
        <ul>
          {threads.map((thread) => {
            const notice = anchorNotice(thread.status);
            return (
              <li key={thread.id}>
                <button
                  type="button"
                  {...{ [ROW]: thread.id }}
                  aria-current={thread.id === activeId || undefined}
                  onClick={() => {
                    if (inPlace(thread)) onShow(thread.anchor);
                    reopen(thread.id, { focus: true });
                  }}
                >
                  <span className="review-discussion-question">
                    {thread.question}
                  </span>
                  <span className="review-discussion-place">
                    <span title={selectionLabel(thread.anchor)}>
                      {selectionLabel(thread.anchor)}
                    </span>
                    {notice && (
                      <span className="selection-mini-outdated">
                        {notice.label}
                      </span>
                    )}
                  </span>
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </nav>
  );
}

/** The open discussion when the diff has no line to draw it on. */
export function DiscussionWithoutLines() {
  const discussion = useContext(SelectionDiscussionContext);
  const thread = discussion?.threads.find(
    ({ id }) => id === discussion.activeId
  );
  if (!discussion || !thread || inPlace(thread)) return null;

  return (
    <div className="review-discussion">
      <MiniThread
        key={thread.id}
        thread={thread}
        discussion={discussion}
        onClosed={() => {
          focusRow(thread.id);
        }}
      />
    </div>
  );
}
