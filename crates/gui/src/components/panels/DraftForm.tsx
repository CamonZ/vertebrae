import type { FormEvent, KeyboardEvent, ReactNode } from "react";
import { Button, type ButtonSize } from "../atoms/Button";
import { DRAFT_CREATE_SHORTCUT, matchesExactChatShortcut, shortcutTooltip } from "../ChatWindow/chatShortcuts";

interface DraftFormProps {
  label: string;
  className: string;
  testId?: string | undefined;
  onSubmit: () => void;
  children: ReactNode;
}

export function DraftForm({ label, className, testId, onSubmit, children }: DraftFormProps) {
  const submit = (event: FormEvent | KeyboardEvent) => {
    event.preventDefault();
    onSubmit();
  };

  const submitWithShortcut = (event: KeyboardEvent<HTMLFormElement>) => {
    if (matchesExactChatShortcut(event, DRAFT_CREATE_SHORTCUT)) submit(event);
  };

  return (
    <form className={className} data-testid={testId} aria-label={label} onSubmit={submit} onKeyDown={submitWithShortcut}>
      {children}
    </form>
  );
}

export interface DraftSubmitProps {
  label: string;
  busy: boolean;
  disabled: boolean;
  testId: string;
  size?: ButtonSize;
}

export function DraftSubmit({ label, busy, disabled, testId, size = "md" }: DraftSubmitProps) {
  return (
    <Button
      type="submit"
      size={size}
      variant="primary"
      loading={busy}
      disabled={disabled}
      title={shortcutTooltip(label, DRAFT_CREATE_SHORTCUT)}
      data-testid={testId}
    >
      {label}
    </Button>
  );
}
