import { useCallback, useEffect, useRef, useState, type FocusEvent, type KeyboardEvent, type ReactNode } from "react";
import { Button } from "../atoms/Button";
import { Spinner } from "../Spinner";
import { commentShortcutText } from "../ChatWindow/chatShortcuts";
import { decideCommit, type CommitTrigger } from "./inlineEditModel";

export interface InlineEditFieldProps {
  label: string;
  value: string;
  placeholder?: string;
  multiline?: boolean;
  rows?: number;
  resize?: "none" | "vertical";
  onSave: (value: string) => Promise<void>;
  validate?: (value: string) => string | null;
  allowEmpty?: boolean;
  startInEditMode?: boolean;
  onCancel?: () => void;
  clearOnSave?: boolean;
  onDelete?: () => void;
  monospace?: boolean;
  disabled?: boolean;
  renderDisplay?: (value: string) => ReactNode;
  inputClassName?: string;
}

const SHELL = "-mx-1.5 min-w-0 rounded-[var(--radius-md)] border px-1.5 py-0.5";
const TEXT = "text-content text-[var(--color-fg)]";

type FieldElement = HTMLInputElement | HTMLTextAreaElement;

function useInlineEdit(props: InlineEditFieldProps) {
  const { value, allowEmpty = true, validate, onSave, onCancel, startInEditMode = false, clearOnSave = false, disabled = false } = props;

  const [isEditing, setIsEditing] = useState(startInEditMode);
  const [draft, setDraft] = useState(value);
  const [isSaving, setIsSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!isEditing) setDraft(value);
  }, [value, isEditing]);

  const edit = useCallback(() => {
    if (disabled) return;
    setDraft(value);
    setError(null);
    setIsEditing(true);
  }, [disabled, value]);

  const cancel = useCallback(() => {
    setIsEditing(false);
    setDraft(value);
    setError(null);
    onCancel?.();
  }, [value, onCancel]);

  const finishSave = useCallback((trigger: CommitTrigger) => {
    if (clearOnSave) setDraft("");
    if (!clearOnSave || trigger === "blur") setIsEditing(false);
  }, [clearOnSave]);

  const commit = useCallback(async (trigger: CommitTrigger) => {
    const decision = decideCommit(draft, { value, allowEmpty, alwaysSave: startInEditMode, validate }, trigger);

    if (decision.kind === "close") { cancel(); return; }
    if (decision.kind === "reject") { setError(decision.error); return; }

    setIsSaving(true);
    setError(null);
    try {
      await onSave(decision.value);
      finishSave(trigger);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to save");
    } finally {
      setIsSaving(false);
    }
  }, [draft, value, allowEmpty, startInEditMode, validate, onSave, cancel, finishSave]);

  const change = useCallback((next: string) => {
    setDraft(next);
    setError(null);
  }, []);

  return { isEditing, draft, isSaving, error, edit, cancel, commit, change };
}

function EditFooter({ isSaving, onSave, onCancel, onDelete }: {
  isSaving: boolean;
  onSave: () => void;
  onCancel: () => void;
  onDelete: (() => void) | undefined;
}) {
  const keepFocus = (event: React.MouseEvent) => { event.preventDefault(); };

  return (
    <div className="mt-1.5 flex items-center gap-2" onMouseDown={keepFocus}>
      {onDelete && (
        <Button variant="ghost" size="sm" onClick={onDelete} disabled={isSaving}>
          Remove
        </Button>
      )}
      <span className="flex-1 text-secondary text-[var(--color-fg-mute)]">
        {commentShortcutText()} to save · Esc to cancel
      </span>
      <Button variant="ghost" size="sm" onClick={onCancel} disabled={isSaving}>
        Cancel
      </Button>
      <Button variant="primary" size="sm" onClick={onSave} loading={isSaving}>
        Save
      </Button>
    </div>
  );
}

const FIELD_DEFAULTS = {
  placeholder: "",
  multiline: false,
  rows: 4,
  resize: "vertical",
  monospace: false,
  disabled: false,
  inputClassName: "",
} as const;

type EditState = ReturnType<typeof useInlineEdit>;

function isSubmitKey(event: KeyboardEvent<FieldElement>, multiline: boolean): boolean {
  return event.key === "Enter" && (!multiline || event.metaKey || event.ctrlKey);
}

function fieldClassName(monospace: boolean, extra: string): string {
  return `block w-full min-w-0 border-0 bg-transparent p-0 ${TEXT} placeholder:text-[var(--color-fg-faint)] disabled:opacity-60 read-only:opacity-60 ${monospace ? "font-mono" : ""} ${extra}`;
}

function FieldInput({ props, state }: { props: InlineEditFieldProps; state: EditState }) {
  const { label, placeholder, multiline, rows, resize, monospace, disabled, inputClassName } = { ...FIELD_DEFAULTS, ...props };
  const inputRef = useRef<FieldElement>(null);

  useEffect(() => {
    const input = inputRef.current;
    if (!input) return;
    input.focus();
    if (input instanceof HTMLInputElement) input.select();
  }, []);

  const onKeyDown = (event: KeyboardEvent<FieldElement>) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      state.cancel();
    } else if (isSubmitKey(event, multiline)) {
      event.preventDefault();
      void state.commit("submit");
    }
  };

  const shared = {
    "aria-label": label,
    "aria-invalid": state.error ? true : undefined,
    "aria-busy": state.isSaving || undefined,
    value: state.draft,
    placeholder,
    disabled,
    readOnly: state.isSaving,
    onChange: (event: React.ChangeEvent<FieldElement>) => { state.change(event.target.value); },
    onKeyDown,
  };

  return multiline ? (
    <textarea ref={inputRef as React.RefObject<HTMLTextAreaElement>} rows={rows} {...shared} className={`${fieldClassName(monospace, inputClassName)} ${resize === "none" ? "resize-none" : "resize-y"}`} />
  ) : (
    <input ref={inputRef as React.RefObject<HTMLInputElement>} type="text" {...shared} className={fieldClassName(monospace, inputClassName)} />
  );
}

function EditView({ props, state }: { props: InlineEditFieldProps; state: EditState }) {
  const multiline = props.multiline === true;

  const onBlur = (event: FocusEvent<HTMLDivElement>) => {
    const leftWindow = event.target === document.activeElement;
    const stayedInside = event.currentTarget.contains(event.relatedTarget as Node | null);
    if (leftWindow || stayedInside || state.isSaving) return;
    void state.commit("blur");
  };

  return (
    <div className="min-w-0 flex-1" data-owns-escape="" onBlur={onBlur}>
      <div className={`relative ${SHELL} border-[var(--color-line-strong)] bg-bg-1`} data-focus-halo="within">
        <FieldInput props={props} state={state} />
        {!multiline && state.isSaving && (
          <span className="absolute right-1.5 top-1/2 -translate-y-1/2 text-[var(--color-fg-mute)]" aria-label="Saving">
            <Spinner />
          </span>
        )}
      </div>

      {multiline && (
        <EditFooter isSaving={state.isSaving} onSave={() => { void state.commit("submit"); }} onCancel={state.cancel} onDelete={props.onDelete} />
      )}

      {state.error && (
        <p role="alert" className="mt-1 text-secondary text-[var(--color-err)]">
          {state.error}
        </p>
      )}
    </div>
  );
}

function DisplayContent({ props }: { props: InlineEditFieldProps }) {
  const { value, placeholder, monospace, multiline, renderDisplay } = { ...FIELD_DEFAULTS, placeholder: `Add ${props.label.toLowerCase()}`, ...props };

  if (value === "") {
    return <span className={`${TEXT} text-[var(--color-fg-mute)]`}>{placeholder}</span>;
  }

  if (renderDisplay) return <>{renderDisplay(value)}</>;

  return (
    <span className={`${TEXT} ${monospace ? "font-mono" : ""} ${multiline ? "whitespace-pre-wrap" : ""}`}>
      {value}
    </span>
  );
}

function isActivationKey(event: KeyboardEvent<HTMLDivElement>): boolean {
  return event.target === event.currentTarget && (event.key === "Enter" || event.key === " ");
}

function DisplayView({ props, onEdit }: { props: InlineEditFieldProps; onEdit: () => void }) {
  const disabled = props.disabled === true;

  return (
    <div
      role="button"
      tabIndex={disabled ? -1 : 0}
      aria-disabled={disabled || undefined}
      title={`Edit ${props.label.toLowerCase()}`}
      data-inline-edit={props.label}
      onClick={onEdit}
      onKeyDown={(event) => {
        if (!isActivationKey(event)) return;
        event.preventDefault();
        onEdit();
      }}
      className={`${SHELL} border-transparent transition-colors ${disabled ? "" : "cursor-text hover:bg-bg-hover"}`}
    >
      <DisplayContent props={props} />
    </div>
  );
}

export function InlineEditField(props: InlineEditFieldProps) {
  const state = useInlineEdit(props);

  return state.isEditing ? <EditView props={props} state={state} /> : <DisplayView props={props} onEdit={state.edit} />;
}
