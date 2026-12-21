import { useState, type ReactNode } from "react";
import { Button } from "../atoms/Button";
import { SegmentedControl } from "../molecules/SegmentedControl";
import { ErrorText } from "./ErrorText";

const MODES = [
  { value: "builder", label: "Builder" },
  { value: "raw", label: "JSON" },
] as const;

interface ModalDraft {
  mode: "builder" | "raw";
}

interface BuilderSectionProps<D extends ModalDraft> {
  label: string;
  value: D;
  switchMode: (value: D) => D | { error: string };
  onChange: (value: D) => void;
  testId: string;
  children: ReactNode;
}

export function BuilderSection<D extends ModalDraft>({ label, value, switchMode, onChange, testId, children }: BuilderSectionProps<D>) {
  const [switchError, setSwitchError] = useState<string | null>(null);

  const toggle = () => {
    const next = switchMode(value);
    if ("error" in next) {
      setSwitchError(next.error);
      return;
    }

    setSwitchError(null);
    onChange(next);
  };

  return (
    <section className="flex flex-col gap-2" aria-label={label} data-testid={testId}>
      <div className="flex items-center justify-between">
        <span className="text-secondary text-[var(--color-fg-mute)]">{label}</span>
        <SegmentedControl ariaLabel={`${label} editor`} options={MODES} value={value.mode} onChange={(mode) => { if (mode !== value.mode) toggle(); }} />
      </div>

      {switchError && <ErrorText role="alert">{switchError}</ErrorText>}

      {children}
    </section>
  );
}

interface RowActionsProps {
  label: string;
  index: number;
  count: number;
  onMove?: (to: number) => void;
  onRemove: () => void;
  minimum?: number;
}

export function RowActions({ label, index, count, onMove, onRemove, minimum = 0 }: RowActionsProps) {
  return (
    <div className="flex flex-shrink-0 items-center gap-0.5">
      {onMove && (
        <>
          <Button size="sm" variant="ghost" aria-label={`Move ${label} up`} disabled={index === 0} onClick={() => { onMove(index - 1); }}>↑</Button>
          <Button size="sm" variant="ghost" aria-label={`Move ${label} down`} disabled={index === count - 1} onClick={() => { onMove(index + 1); }}>↓</Button>
        </>
      )}
      <Button size="sm" variant="ghost" aria-label={`Remove ${label}`} disabled={count <= minimum} onClick={onRemove}>×</Button>
    </div>
  );
}
