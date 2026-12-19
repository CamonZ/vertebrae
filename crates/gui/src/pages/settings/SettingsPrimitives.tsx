import type { ReactNode } from "react";
import { Button } from "../../components/atoms/Button";
import { Icon } from "../../components/atoms/Icon";

export function SettingRow({ label, description, children, anchor = false }: {
  label: string; description: string; children: ReactNode; anchor?: boolean;
}) {
  return (
    <div className="grid gap-3 py-4 sm:grid-cols-[minmax(0,1fr)_minmax(220px,320px)] sm:items-center sm:gap-8">
      <div>
        <p className="text-content font-medium text-[var(--color-fg)]" data-settings-anchor={anchor ? "" : undefined}>{label}</p>
        <p className="mt-1 text-content leading-5 text-[var(--color-fg-soft)]">{description}</p>
      </div>
      <div>{children}</div>
    </div>
  );
}

export function SaveIndicator({ visible }: { visible: boolean }) {
  if (!visible) return null;
  return (
    <span className="inline-flex items-center gap-1.5 text-secondary text-[var(--color-ok)]" data-testid="settings-saved-indicator" role="status">
      <Icon size="sm" label="Saved" className="animate-fade-in-up" data-testid="settings-saved-icon">
        <path d="m5 12 4 4L19 6" />
      </Icon>
      Saved
    </span>
  );
}

export function UpdateStateMessage({ children, intent, testId, busy = false }: {
  children: ReactNode; intent: "status" | "alert"; testId: string; busy?: boolean;
}) {
  const tone =
    intent === "alert"
      ? "border-[var(--color-err)]/30 bg-[var(--color-err-wash)] text-[var(--color-err)]"
      : "border-dashed border-[var(--color-line-strong)] text-[var(--color-fg-mute)]";
  return (
    <div className={`mt-8 rounded-[var(--radius-md)] border p-5 text-content ${tone}`} data-testid={testId} role={intent} aria-busy={busy}>
      {children}
    </div>
  );
}

export interface KeyValueItem { label: string; value: string; mono?: boolean; breakAll?: boolean; }

export function KeyValueGrid({ items, className, testId }: {
  items: readonly KeyValueItem[]; className: string; testId?: string;
}) {
  return (
    <dl className={className} data-testid={testId}>
      {items.map((item) => (
        <div key={item.label} className="min-w-0">
          <dt className="text-secondary text-[var(--color-fg-mute)]">{item.label}</dt>
          <dd className={`mt-1 text-content text-[var(--color-fg)]${item.mono ? " font-mono" : ""}${item.breakAll ? " break-all" : ""}`}>
            {item.value}
          </dd>
        </div>
      ))}
    </dl>
  );
}

export function DialogFooter({ onCancel, onConfirm, cancelTestId, confirmTestId, confirmLabel }: {
  onCancel: () => void; onConfirm: () => void; cancelTestId: string; confirmTestId: string; confirmLabel: string;
}) {
  return (
    <div className="flex flex-col-reverse gap-2 border-t border-[var(--color-line)] pt-4 sm:flex-row sm:justify-end">
      <Button variant="ghost" onClick={onCancel} data-testid={cancelTestId}>Cancel</Button>
      <Button variant="primary" onClick={onConfirm} data-testid={confirmTestId}>{confirmLabel}</Button>
    </div>
  );
}
