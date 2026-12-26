export type EntityIdKind =
  | "task"
  | "step"
  | "workflow"
  | "step execution"
  | "task run"
  | "chat session"
  | "application";

export interface FormattedEntityIdOptions {
  taskKey?: string | null | undefined;
  kind?: EntityIdKind | undefined;
  length?: number | undefined;
  full?: boolean | undefined;
  emptyValue?: string | undefined;
}

export interface EntityIdPresentation {
  display: string;
  copyValue: string | null;
  isKey: boolean;
}

function normalizedTaskKey(
  kind: EntityIdKind,
  taskKey: string | null | undefined
): string {
  if (kind !== "task" || typeof taskKey !== "string") return "";
  return taskKey.trim();
}

export function resolveEntityId(
  id: string | null | undefined,
  options: FormattedEntityIdOptions = {}
): EntityIdPresentation {
  const key = normalizedTaskKey(options.kind ?? "task", options.taskKey);
  if (key) {
    return { display: key, copyValue: key, isKey: true };
  }
  if (!id) {
    return { display: options.emptyValue ?? "-", copyValue: null, isKey: false };
  }
  return {
    display: options.full ? id : id.slice(0, options.length ?? 8),
    copyValue: id,
    isKey: false,
  };
}

export function formatEntityId(
  id: string | null | undefined,
  options: FormattedEntityIdOptions = {}
): string {
  return resolveEntityId(id, options).display;
}

export function entityShellMeta(
  label: string,
  id: string | null | undefined,
  resolved: EntityIdPresentation & { copyValue: string },
  full: boolean
) {
  const fullId = id ?? resolved.copyValue;
  const title = resolved.isKey
    ? `${label} ${resolved.display}`
    : `${label} ID: ${fullId}`;
  const displayMode = resolved.isKey ? "key" : full ? "full" : "short";
  return { fullId, title, displayMode };
}
