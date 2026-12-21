import { useEffect, useRef } from "react";
import { Button } from "../atoms/Button";
import { numberedKeys, ticketCount } from "./numbering";

interface ConfirmNumberingProps {
  prefix: string;
  count: number;
  onConfirm: () => void;
  onCancel: () => void;
}

export function ConfirmNumbering({ prefix, count, onConfirm, onCancel }: ConfirmNumberingProps) {
  const cancelRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    cancelRef.current?.focus();
  }, []);

  return (
    <div
      role="group"
      aria-label="Confirm ticket numbering"
      className="flex flex-col gap-3 rounded-[var(--radius-md)] bg-[var(--color-bg-2)] px-3 py-3 text-secondary text-[var(--color-fg-soft)]"
      data-testid="confirm-numbering"
    >
      <p>
        Number {ticketCount(count)} as {numberedKeys(prefix, count)}? You can’t change or remove the prefix afterwards.
      </p>

      <div className="flex flex-wrap justify-end gap-2">
        <Button ref={cancelRef} size="sm" variant="ghost" onClick={onCancel}>Go back</Button>
        <Button size="sm" variant="primary" onClick={onConfirm} data-testid="confirm-numbering-submit">
          Number {ticketCount(count)}
        </Button>
      </div>
    </div>
  );
}
