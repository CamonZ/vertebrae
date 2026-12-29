import { useEffect, useLayoutEffect, useRef, type KeyboardEvent, type ReactNode, type RefObject } from "react";
import {
  DIFF_COMPOSER_SEND_SHORTCUT,
  DIFF_COMPOSER_SUBMIT_SHORTCUT,
  DISCUSSION_EDIT_SHORTCUT,
  shortcutText,
} from "../../ChatWindow/chatShortcuts";
import { useCaretAtEnd, useDraftText, type Draft } from "../../../dictation/drafts";
import { commentEditorProps, useDraftDictation } from "../../../dictation/useDraftDictation";
import { CommentDictation, CommentDictationButton } from "../../ChatWindow/CommentDictation";
import { focusKeepProps } from "../../../utils/focusKeep";
import { useKeepFocus } from "../../../hooks/useKeepFocus";

function fitTextarea(el: HTMLTextAreaElement) {
  const borders = el.offsetHeight - el.clientHeight;
  el.style.height = "auto";
  el.style.height = `${String(el.scrollHeight + borders)}px`;
}

function useFocusOnMount(ref: RefObject<HTMLTextAreaElement | null>) {
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    let frame = 0;
    let attempts = 0;
    const attempt = () => {
      if (!el.isConnected || document.activeElement === el) return;
      const active = document.activeElement;
      if (attempts > 0 && (active instanceof HTMLTextAreaElement || active instanceof HTMLInputElement)) return;
      el.focus({ preventScroll: true });
      if (document.activeElement !== el && ++attempts < 30) frame = requestAnimationFrame(attempt);
    };
    attempt();
    return () => { cancelAnimationFrame(frame); };
  }, [ref]);
}

interface EditorProps {
  label: string;
  placeholder?: string;
  draft: Draft;
  submitLabel: string;
  testIdPrefix: string;
  onSubmit: () => void;
  onCancel: () => void;
  onSendToMain?: (() => void) | undefined;
  /** Has the agent change the code, where there is no main chat. */
  onEdit?: ((request: string) => void) | undefined;
  disabled?: boolean;
}

interface EditorKeys extends Pick<EditorProps, "onCancel" | "onSubmit" | "onSendToMain"> {
  canSubmit: boolean;
  onEdit: (() => void) | undefined;
}

/** ⌘⇧↵ edits the code where that can be asked, else sends to the main chat. */
function sendShifted({ canSubmit, onEdit, onSendToMain }: EditorKeys, repeat: boolean) {
  if (!onEdit) onSendToMain?.();
  else if (canSubmit && !repeat) onEdit();
}

function send(event: KeyboardEvent<HTMLTextAreaElement>, keys: EditorKeys) {
  const { altKey, shiftKey, repeat } = event;
  if (altKey) return;
  if (shiftKey) sendShifted(keys, repeat);
  else if (keys.canSubmit) keys.onSubmit();
}

function handleEditorKeyDown(event: KeyboardEvent<HTMLTextAreaElement>, keys: EditorKeys) {
  const { key } = event;
  if (event.nativeEvent.isComposing || (key !== "Escape" && key !== "Enter")) return;
  if (key === "Escape") {
    event.preventDefault();
    keys.onCancel();
  } else if (event.metaKey || event.ctrlKey) {
    event.preventDefault();
    send(event, keys);
  }
}

const submitKeys = shortcutText(DIFF_COMPOSER_SUBMIT_SHORTCUT);
const sendKeys = shortcutText(DIFF_COMPOSER_SEND_SHORTCUT);
const editKeys = shortcutText(DISCUSSION_EDIT_SHORTCUT);

function EditorHint({ submitLabel, onSendToMain, onEdit }: Pick<EditorProps, "submitLabel" | "onSendToMain" | "onEdit">) {
  return (
    <span className="diff-comment-editor-hint" aria-hidden="true">
      <kbd>{submitKeys}</kbd> {submitLabel.toLowerCase()}
      {onSendToMain && <>{" · "}<kbd>{sendKeys}</kbd> send to main chat</>}
      {onEdit && <>{" · "}<kbd>{editKeys}</kbd> edit code</>}
      {" · "}<kbd>esc</kbd> cancel
    </span>
  );
}

export function CommentEditor({
  label, placeholder, draft, submitLabel, testIdPrefix, onSubmit, onCancel,
  onSendToMain, onEdit, disabled,
}: EditorProps): ReactNode {
  const value = useDraftText(draft);
  const canSubmit = Boolean(value.trim()) && !disabled;
  const edit = onEdit && (() => { onEdit(value.trim()); });
  const inputRef = useRef<HTMLTextAreaElement>(null);
  useCaretAtEnd(inputRef);
  const dictation = useDraftDictation(draft, inputRef);
  useKeepFocus(inputRef);
  useFocusOnMount(inputRef);
  useLayoutEffect(() => { if (inputRef.current) fitTextarea(inputRef.current); }, [value]);
  return (
    <div className="diff-comment-editor" {...commentEditorProps} onKeyDown={dictation.holdToDictate}>
      <textarea
        ref={inputRef}
        autoFocus
        {...focusKeepProps}
        aria-label={label}
        placeholder={placeholder}
        data-testid={`${testIdPrefix}-input`}
        value={value}
        rows={2}
        onChange={(e) => {
          dictation.edited(e.target.value, e.target.selectionEnd);
          draft.write(e.target.value);
        }}
        onKeyDown={(e) => { handleEditorKeyDown(e, { canSubmit, onCancel, onSubmit, onSendToMain, onEdit: edit }); }}
      />
      <CommentDictation dictation={dictation} />
      <div className="diff-comment-editor-actions">
        <EditorHint {...{ submitLabel, onSendToMain, onEdit }} />
        <div className="diff-comment-editor-buttons">
          <CommentDictationButton dictation={dictation} />
          <button type="button" title="Cancel (Esc)" onClick={onCancel}>Cancel</button>
          {onSendToMain && (
            <button type="button" title={`${DIFF_COMPOSER_SEND_SHORTCUT.label} (${sendKeys})`} aria-keyshortcuts="Meta+Shift+Enter" onClick={onSendToMain}>
              Send to main chat
            </button>
          )}
          {onEdit && (
            <button type="button" title={`Lets the agent change the code (${editKeys})`} aria-keyshortcuts="Meta+Shift+Enter" disabled={!canSubmit} onClick={edit}>
              Edit code
            </button>
          )}
          <button type="button" data-primary data-testid={`${testIdPrefix}-submit`} title={`${submitLabel} (${submitKeys})`} aria-keyshortcuts="Meta+Enter" disabled={!canSubmit} onClick={onSubmit}>
            {submitLabel}
          </button>
        </div>
      </div>
    </div>
  );
}
