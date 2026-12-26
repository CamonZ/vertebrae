import {
  useState,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from "react";
import type { Level } from "../../bindings";
import { levelTextColor } from "./TaskLevelLabel";
import {
  entityShellMeta,
  formatEntityId,
  resolveEntityId,
  type EntityIdKind,
} from "./entityIdFormat";

export {
  formatEntityId,
  resolveEntityId,
  type EntityIdKind,
  type EntityIdPresentation,
} from "./entityIdFormat";

interface BaseEntityIdProps {
  id: string | null | undefined;
  taskKey?: string | null | undefined;
  kind?: EntityIdKind;
  className?: string;
  testId?: string;
  emptyValue?: string;
  copyable?: boolean;
  level?: Level | null;
}

function taskLevelColor(
  kind: EntityIdKind | undefined,
  level: Level | null | undefined
): string | undefined {
  if (kind !== "task" || level == null) return undefined;
  return levelTextColor(level);
}

interface CopyIdButtonProps {
  id: string;
  label: string;
  isKey?: boolean | undefined;
  className?: string;
}

function capitalize(value: string): string {
  return value.charAt(0).toUpperCase() + value.slice(1);
}

function kindLabel(kind: EntityIdKind): string {
  return capitalize(kind);
}

export function CopyIcon({ className = "h-3 w-3" }: { className?: string } = {}): ReactNode {
  return (
    <svg
      className={className}
      fill="none"
      stroke="currentColor"
      viewBox="0 0 24 24"
      aria-hidden="true"
    >
      <rect x="9" y="9" width="11" height="11" rx="2" strokeWidth={1.7} />
      <path
        strokeLinecap="round"
        strokeLinejoin="round"
        strokeWidth={1.7}
        d="M5 15H4a2 2 0 01-2-2V4a2 2 0 012-2h9a2 2 0 012 2v1"
      />
    </svg>
  );
}

export function CopyIdButton({
  id,
  label,
  isKey = false,
  className,
}: CopyIdButtonProps): ReactNode {
  const [copied, setCopied] = useState(false);

  const copy = async () => {
    try {
      await navigator.clipboard.writeText(id);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1200);
    } catch (error) {
      console.error("Failed to copy entity ID", error);
    }
  };

  const handleCopy = async (event: MouseEvent<HTMLSpanElement>) => {
    event.preventDefault();
    event.stopPropagation();
    await copy();
  };

  const handleKeyDown = async (event: KeyboardEvent<HTMLSpanElement>) => {
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      event.stopPropagation();
      await copy();
    }
  };

  const copyLabel = isKey ? `Copy ${label} key` : `Copy full ${label} ID`;
  const copiedLabel = isKey ? `Copied ${label} key` : `Copied ${label} ID`;

  return (
    <span
      role="button"
      tabIndex={0}
      onClick={handleCopy}
      onKeyDown={handleKeyDown}
      className={[
        "inline-flex h-4 w-4 shrink-0 cursor-pointer items-center justify-center rounded-[var(--radius-md)] text-fg-mute transition-colors hover:bg-bg-hover hover:text-fg",
        className,
      ]
        .filter(Boolean)
        .join(" ")}
      title={copied ? "Copied" : copyLabel}
      aria-label={copied ? copiedLabel : copyLabel}
    >
      <CopyIcon />
    </span>
  );
}

function EntityIdShell({
  id,
  taskKey,
  kind = "task",
  className,
  testId,
  full = false,
  copyClassName,
  emptyValue,
  copyable = true,
  level,
  children,
}: BaseEntityIdProps & {
  full?: boolean;
  copyClassName?: string;
  children: ReactNode;
}): ReactNode {
  const label = kind === "task" && level ? capitalize(level) : kindLabel(kind);
  const resolved = resolveEntityId(id, { taskKey, kind, full, emptyValue });

  if (!resolved.copyValue) {
    return (
      <span data-testid={testId} className={className} title="-">
        {resolved.display}
      </span>
    );
  }

  const { fullId, title, displayMode } = entityShellMeta(
    label,
    id,
    { ...resolved, copyValue: resolved.copyValue },
    full
  );

  return (
    <span
      data-testid={testId}
      className={["inline-flex items-center gap-1", className]
        .filter(Boolean)
        .join(" ")}
      title={title}
      data-full-id={fullId}
      data-id-display={displayMode}
    >
      {children}
      {copyable && (
        <CopyIdButton
          id={resolved.copyValue}
          label={label.toLowerCase()}
          isKey={resolved.isKey}
          className={copyClassName}
        />
      )}
    </span>
  );
}

export function ScanIdentifier({
  id,
  taskKey,
  kind = "task",
  className,
  testId,
  emptyValue,
  copyable,
  level,
}: BaseEntityIdProps): ReactNode {
  const textColor = taskLevelColor(kind, level) ?? "text-fg-mute";
  return (
    <EntityIdShell
      id={id}
      taskKey={taskKey}
      kind={kind}
      level={level}
      emptyValue={emptyValue}
      copyable={copyable}
      className={["font-mono text-secondary", textColor, className]
        .filter(Boolean)
        .join(" ")}
      testId={testId}
    >
      <code>{formatEntityId(id, { taskKey, kind })}</code>
    </EntityIdShell>
  );
}

export function IdentityBadge({
  id,
  taskKey,
  kind = "task",
  className,
  testId,
  emptyValue,
  copyable,
  level,
}: BaseEntityIdProps): ReactNode {
  // The level is conveyed by surrounding affordances (e.g. the tree's level
  // mark), so the badge renders in a single neutral tone rather than a
  // per-level tint. `level` is still used for the accessible label/title.
  const textColor = "text-fg-mute";
  return (
    <EntityIdShell
      id={id}
      taskKey={taskKey}
      kind={kind}
      level={level}
      emptyValue={emptyValue}
      copyable={copyable}
      className={[
        "rounded-[var(--radius-md)] bg-bg-2 px-1.5 py-0.5 font-mono text-meta",
        textColor,
        className,
      ]
        .filter(Boolean)
        .join(" ")}
      testId={testId}
    >
      <code>{formatEntityId(id, { taskKey, kind })}</code>
    </EntityIdShell>
  );
}

export function NavigableReference({
  id,
  taskKey,
  kind = "task",
  className,
  testId,
  emptyValue,
  copyable,
  level,
}: BaseEntityIdProps): ReactNode {
  const textColor = taskLevelColor(kind, level) ?? "text-fg-soft";
  return (
    <EntityIdShell
      id={id}
      taskKey={taskKey}
      kind={kind}
      level={level}
      emptyValue={emptyValue}
      copyable={copyable}
      className={["font-mono text-secondary transition-colors", textColor, className]
        .filter(Boolean)
        .join(" ")}
      testId={testId}
    >
      <code>{formatEntityId(id, { taskKey, kind })}</code>
    </EntityIdShell>
  );
}

export function DiagnosticId({
  id,
  taskKey,
  kind = "task run",
  className,
  testId,
  emptyValue,
  copyable,
  level,
}: BaseEntityIdProps): ReactNode {
  const textColor = taskLevelColor(kind, level) ?? "text-fg";
  return (
    <EntityIdShell
      id={id}
      taskKey={taskKey}
      kind={kind}
      level={level}
      full
      emptyValue={emptyValue}
      copyable={copyable}
      className={["break-all font-mono text-secondary", textColor, className]
        .filter(Boolean)
        .join(" ")}
      testId={testId}
      copyClassName="self-start"
    >
      <code className="break-all">{formatEntityId(id, { taskKey, kind, full: true })}</code>
    </EntityIdShell>
  );
}
