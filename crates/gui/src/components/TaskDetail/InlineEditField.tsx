import { useState, useCallback, useRef, useEffect, type KeyboardEvent, type ChangeEvent } from "react";

export interface InlineEditFieldProps {
  value: string;
  placeholder?: string;
  multiline?: boolean;
  rows?: number;
  resize?: "none" | "vertical" | "horizontal" | "both";
  onSave: (value: string) => Promise<void>;
  validate?: (value: string) => string | null;
  allowEmpty?: boolean;
  displayClassName?: string;
  displayPadding?: string;
  startInEditMode?: boolean;
  onCancel?: () => void;
  clearOnSave?: boolean;
  prefix?: React.ReactNode;
  compact?: boolean;
  onDelete?: () => void;
  isDeleting?: boolean;
  monospace?: boolean;
  disabled?: boolean;
  renderDisplay?: (value: string) => React.ReactNode;
}

const RESIZE_CLASSES = { none: "resize-none", vertical: "resize-y", horizontal: "resize-x", both: "resize" } as const;

const SpinnerIcon = () => (
  <svg className="h-4 w-4 animate-spin" fill="none" viewBox="0 0 24 24">
    <circle className="opacity-25" cx="12" cy="12" r="10" stroke="currentColor" strokeWidth="4" />
    <path className="opacity-75" fill="currentColor" d="M4 12a8 8 0 018-8V0C5.373 0 0 5.373 0 12h4zm2 5.291A7.962 7.962 0 014 12H0c0 3.042 1.135 5.824 3 7.938l3-2.647z" />
  </svg>
);

function ActionButtons({
  compact, multiline, disabled, isSubmitting, isDeleting, onSave, onCancel, onDelete,
}: {
  compact: boolean; multiline: boolean; disabled: boolean; isSubmitting: boolean; isDeleting: boolean;
  onSave: () => void; onCancel: () => void; onDelete: (() => void) | undefined;
}) {
  const pad = compact ? "p-1" : "p-1.5";
  const busy = disabled || isSubmitting || isDeleting;
  return (
    <div className={`flex-shrink-0 flex items-center gap-1 ${compact ? "mt-0.5" : "mt-1.5"}`}>
      <button type="button" onClick={onSave} disabled={busy} className={`${pad} rounded text-warn hover:bg-warn/10 transition-colors disabled:opacity-50 cursor-pointer`} title={multiline ? "Save (Ctrl+Enter)" : "Save (Enter)"} aria-label="Save">
        {isSubmitting ? <SpinnerIcon /> : (
          <svg className="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24"><path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M5 13l4 4L19 7" /></svg>
        )}
      </button>
      <button type="button" onClick={onCancel} disabled={isSubmitting || isDeleting} className={`${pad} rounded text-fg-mute hover:bg-bg-2 hover:text-fg transition-colors disabled:opacity-50 cursor-pointer`} title="Cancel (Esc)" aria-label="Cancel">
        <svg className="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24"><path strokeLinecap="round" strokeLinejoin="round" strokeWidth={2} d="M6 18L18 6M6 6l12 12" /></svg>
      </button>
      {onDelete && (
        <button type="button" onClick={onDelete} disabled={busy} className={`${pad} rounded text-fg-mute hover:bg-err/10 hover:text-err transition-colors disabled:opacity-50 cursor-pointer`} title="Delete" aria-label="Delete">
          {isDeleting ? <SpinnerIcon /> : (
            <svg className="h-4 w-4" fill="none" stroke="currentColor" viewBox="0 0 24 24"><path strokeLinecap="round" strokeLinejoin="round" strokeWidth={1.5} d="M19 7l-.867 12.142A2 2 0 0116.138 21H7.862a2 2 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16" /></svg>
          )}
        </button>
      )}
    </div>
  );
}

function EditView({
  editValue, placeholder, multiline, rows, resize, prefix, compact, monospace, inputDisabled,
  isSubmitting, isDeleting, disabled, error, inputRef, onChange, onKeyDown, onSave, onCancel, onDelete,
}: {
  editValue: string; placeholder: string; multiline: boolean; rows: number; resize: keyof typeof RESIZE_CLASSES;
  prefix: React.ReactNode; compact: boolean; monospace: boolean; inputDisabled: boolean; isSubmitting: boolean;
  isDeleting: boolean; disabled: boolean; error: string | null;
  inputRef: React.RefObject<HTMLInputElement | HTMLTextAreaElement | null>;
  onChange: (e: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => void;
  onKeyDown: (e: KeyboardEvent<HTMLInputElement | HTMLTextAreaElement>) => void;
  onSave: () => void; onCancel: () => void; onDelete: (() => void) | undefined;
}) {
  const sharedClass = `flex-1 bg-bg-1 border border-border rounded ${compact ? "px-2 py-1" : "px-3 py-2"} text-content ${monospace ? "font-mono" : ""} text-fg placeholder-text-muted disabled:opacity-50`;
  return (
    <div className="flex-1 min-w-0">
      <div className="flex items-start gap-2">
        <span className={`${compact ? "mt-1.5" : "mt-2.5"} h-2 w-2 flex-shrink-0 rounded-full bg-warn`} />
        {prefix}
        {multiline ? (
          <textarea ref={inputRef as React.RefObject<HTMLTextAreaElement>} value={editValue} onChange={onChange} onKeyDown={onKeyDown} disabled={inputDisabled} placeholder={placeholder} rows={rows} className={`min-h-0 ${sharedClass} ${RESIZE_CLASSES[resize]}`} />
        ) : (
          <input ref={inputRef as React.RefObject<HTMLInputElement>} type="text" value={editValue} onChange={onChange} onKeyDown={onKeyDown} disabled={inputDisabled} placeholder={placeholder} className={sharedClass} />
        )}
        <ActionButtons compact={compact} multiline={multiline} disabled={disabled} isSubmitting={isSubmitting} isDeleting={isDeleting} onSave={onSave} onCancel={onCancel} onDelete={onDelete} />
      </div>
      {error && <p className="text-secondary text-err ml-4 mt-1">{error}</p>}
    </div>
  );
}

export function InlineEditField({
  value, placeholder = "Click to edit", multiline = false, rows = 4, resize = "vertical",
  onSave, validate, allowEmpty = true, displayClassName = "", displayPadding = "p-2",
  startInEditMode = false, onCancel, clearOnSave = false, prefix, compact = false,
  onDelete, isDeleting = false, monospace = false, disabled = false, renderDisplay,
}: InlineEditFieldProps) {
  const [isEditing, setIsEditing] = useState(startInEditMode);
  const [editValue, setEditValue] = useState(value);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement | HTMLTextAreaElement>(null);

  useEffect(() => { if (!isEditing) setEditValue(value); }, [value, isEditing]);
  useEffect(() => {
    if (isEditing && inputRef.current) {
      inputRef.current.focus();
      if (!startInEditMode && inputRef.current instanceof HTMLInputElement) inputRef.current.select();
    }
  }, [isEditing, startInEditMode]);

  const handleEdit = useCallback(() => {
    if (disabled) return;
    setEditValue(value);
    setIsEditing(true);
    setError(null);
  }, [disabled, value]);

  const handleCancel = useCallback(() => {
    setIsEditing(false);
    setEditValue(value);
    setError(null);
    onCancel?.();
  }, [value, onCancel]);

  const handleSave = useCallback(async () => {
    const trimmed = editValue.trim();
    if (!allowEmpty && !trimmed) { setError("This field cannot be empty"); return; }
    const validationError = validate?.(trimmed);
    if (validationError) { setError(validationError); return; }
    if (!startInEditMode && trimmed === value) { setIsEditing(false); setError(null); return; }

    setIsSubmitting(true);
    setError(null);
    try {
      await onSave(trimmed);
      if (clearOnSave) setEditValue("");
      else setIsEditing(false);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to save");
    } finally {
      setIsSubmitting(false);
    }
  }, [editValue, value, allowEmpty, validate, onSave, startInEditMode, clearOnSave]);

  const handleKeyDown = useCallback((e: KeyboardEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    if (e.key === "Escape") { e.stopPropagation(); handleCancel(); }
    else if (e.key === "Enter" && (!multiline || e.ctrlKey)) { e.preventDefault(); void handleSave(); }
  }, [handleCancel, handleSave, multiline]);

  const handleChange = useCallback((e: ChangeEvent<HTMLInputElement | HTMLTextAreaElement>) => {
    setEditValue(e.target.value);
    if (error) setError(null);
  }, [error]);

  if (isEditing) {
    return (
      <EditView
        editValue={editValue} placeholder={placeholder} multiline={multiline} rows={rows} resize={resize}
        prefix={prefix} compact={compact} monospace={monospace} inputDisabled={disabled || isSubmitting || isDeleting}
        isSubmitting={isSubmitting} isDeleting={isDeleting} disabled={disabled} error={error} inputRef={inputRef}
        onChange={handleChange} onKeyDown={handleKeyDown} onSave={() => { void handleSave(); }} onCancel={handleCancel} onDelete={onDelete}
      />
    );
  }

  const isEmpty = !value;
  return (
    <div onClick={handleEdit} className={`cursor-pointer rounded ${displayPadding} hover:bg-bg-hover transition-colors ${displayClassName}`} title="Click to edit">
      {!isEmpty && renderDisplay ? renderDisplay(value) : (
        <p className={`text-content ${monospace && !isEmpty ? "font-mono" : ""} ${isEmpty ? "text-fg-mute italic" : "text-fg-soft whitespace-pre-wrap leading-relaxed"}`}>
          {value || placeholder}
        </p>
      )}
    </div>
  );
}
