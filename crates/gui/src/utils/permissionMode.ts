import type { LocalChatHarnessKind, PermissionMode } from "../bindings";

const PERMISSION_MODES: readonly PermissionMode[] = [
  "acceptEdits",
  "auto",
  "bypassPermissions",
  "default",
  "dontAsk",
  "plan",
];

// Values persisted before the GUI adopted the core camelCase wire names.
const LEGACY_PERMISSION_MODES: Readonly<Record<string, PermissionMode>> = {
  accept_edits: "acceptEdits",
  bypass_permissions: "bypassPermissions",
  dont_ask: "dontAsk",
};

/** Parses a persisted permission mode, mapping legacy snake_case values. */
export function parsePermissionMode(
  value: unknown
): PermissionMode | undefined {
  if (typeof value !== "string") return undefined;
  if ((PERMISSION_MODES as readonly string[]).includes(value)) {
    return value as PermissionMode;
  }
  return LEGACY_PERMISSION_MODES[value];
}

const CODEX_PERMISSION_MODES: ReadonlySet<PermissionMode> = new Set([
  "default",
  "auto",
  "bypassPermissions",
]);

export function harnessPermissionMode(
  harness: LocalChatHarnessKind,
  mode: PermissionMode | null | undefined
): PermissionMode {
  const requested = mode ?? "default";

  return harness === "codex" && !CODEX_PERMISSION_MODES.has(requested)
    ? "default"
    : requested;
}
