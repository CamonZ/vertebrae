import type { DiscussionBinding } from "../../chat/chatSession";
import { formatEntityId } from "../shared/EntityId";
import { isUnsentDraftLabel } from "../../utils/localChatIndex";
/**
 * Scopes of the focused area, in the chat workspace (decision 49d12c2c §4.1)
 * or on a review: ⌘K opens on the innermost one; the others follow on Tab.
 */
export type ContextScopeId =
  | "chat"
  | "files"
  | "discussions"
  | "background"
  | "review";

export type PaletteScope =
  | "all"
  | "navigate"
  | "tasks"
  | "chats"
  | "workflows"
  | "actions"
  | ContextScopeId;

export const CONTEXT_SCOPE_LABEL: Record<ContextScopeId, string> = {
  chat: "This chat",
  files: "Files",
  discussions: "Discussions",
  background: "Background tasks",
  review: "This review",
};

/**
 * How a context action is reached outside the palette: the key that does the
 * same where focus is (shown, so the palette teaches it), or nothing else.
 */
type PaletteAccess = { key: string } | "palette-only";

export interface PaletteItem {
  /**
   * The command takes one choice before it runs. Choosing the row opens the
   * choices in place; `placeholder`, `heading`, and `verb` describe them.
   */
  argument?: {
    placeholder: string;
    heading: string;
    verb: string;
    load: () => Promise<PaletteItem[]>;
  };
  id: string;
  scope: Exclude<PaletteScope, "all">;
  label: string;
  /** Secondary text: short ID, path, or shortcut. Rendered in mono. */
  detail?: string;
  /** Muted context in the UI font, e.g. the ticket a chat belongs to. */
  hint?: string;
  /** Extra words that should match the query but are not displayed. */
  keywords?: string;
  /** Context actions only: their key, or marked palette-only. */
  access?: PaletteAccess;
  /** Also listed in the focused area's own scopes, after their items. */
  everywhere?: boolean;
  run: () => void | Promise<void>;
}

/** Every whitespace-separated query token must appear in the text. */
export function textMatchesQuery(text: string, query: string): boolean {
  const haystack = text.toLowerCase();
  return query
    .toLowerCase()
    .split(/\s+/)
    .filter(Boolean)
    .every((token) => haystack.includes(token));
}

export function matchesQuery(item: PaletteItem, query: string): boolean {
  const key =
    item.access && item.access !== "palette-only" ? item.access.key : "";

  return textMatchesQuery(
    `${item.label} ${item.hint ?? ""} ${item.detail ?? ""} ${key} ${item.keywords ?? ""}`,
    query
  );
}

/** The index one step from `index` in a list of `length`, wrapping at both ends. */
export function wrapIndex(index: number, step: number, length: number): number {
  if (length === 0) return 0;
  return (((index + step) % length) + length) % length;
}

export function isPaletteShortcut(
  event: Pick<
    KeyboardEvent,
    "key" | "metaKey" | "ctrlKey" | "shiftKey" | "altKey"
  >
): boolean {
  return (
    (event.metaKey || event.ctrlKey) &&
    !event.shiftKey &&
    !event.altKey &&
    event.key.toLowerCase() === "k"
  );
}

/** Rank items whose visible label matches every token above keyword-only hits. */
export function labelMatchesQuery(item: PaletteItem, query: string): boolean {
  const tokens = query.toLowerCase().split(/\s+/).filter(Boolean);
  const label = item.label.toLowerCase();
  return tokens.length > 0 && tokens.every((token) => label.includes(token));
}

/** True when the key event starts in a text field, so "/" types normally. */
export function isTypingTarget(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  const tag = target.tagName;
  return (
    tag === "INPUT" ||
    tag === "TEXTAREA" ||
    tag === "SELECT" ||
    target.isContentEditable
  );
}

/** The chat fields the palette reads; satisfied by stored summaries and live sessions. */
export interface PaletteChatSource {
  id: string;
  label: string;
  title?: string | null;
  association?: unknown;
  projectPath?: string | null;
  updatedAt?: string;
  status?: "open" | "closed";
  hasUserMessage?: boolean;
  discussion?: DiscussionBinding;
  messageCount?: number;
}

export interface PaletteChatEntry {
  sessionId: string;
  label: string;
  /** Linked ticket title, shown beside the chat title. */
  hint?: string;
  /** Linked ticket short ID. */
  detail?: string;
  keywords: string;
  open: boolean;
  projectPath: string | null;
  ticketId: string | null;
  /** The linked ticket's title (association or task list), else empty. */
  ticketTitle: string;
  updatedAt: string | null;
}

function chatTicket(
  association: unknown
): { id: string; title: string } | null {
  if (
    !association ||
    typeof association !== "object" ||
    Array.isArray(association)
  ) {
    return null;
  }
  const record = association as Record<string, unknown>;
  const id = typeof record.ticketId === "string" ? record.ticketId.trim() : "";
  if (!id) return null;
  const title =
    typeof record.ticketTitle === "string" ? record.ticketTitle.trim() : "";
  return { id, title };
}

/**
 * Every chat worth reopening: open sessions plus saved history, most recent
 * first. A chat linked to a ticket matches on the ticket's ID and title and
 * shows the ticket beside its own title.
 */
export function paletteChatEntries(
  sources: Iterable<PaletteChatSource>,
  taskTitles: ReadonlyMap<string, string>,
  taskKeys?: ReadonlyMap<string, string>
): PaletteChatEntry[] {
  const byId = new Map<string, PaletteChatSource>();
  for (const source of sources) {
    const previous = byId.get(source.id);
    byId.set(source.id, previous ? { ...previous, ...source } : source);
  }
  return [...byId.values()]
    .filter(
      (chat) =>
        !chat.discussion &&
        (chat.status === "open" ||
          chat.hasUserMessage === true ||
          isUnsentDraftLabel(chat.label) ||
          (chat.hasUserMessage === undefined && (chat.messageCount ?? 0) > 0))
    )
    .sort((a, b) => (b.updatedAt ?? "").localeCompare(a.updatedAt ?? ""))
    .map((chat) => {
      const ticket = chatTicket(chat.association);
      const ticketTitle = ticket
        ? ticket.title || taskTitles.get(ticket.id) || ""
        : "";
      const label = chat.title?.trim() || chat.label.trim() || "New Chat";
      const ticketKey = ticket ? taskKeys?.get(ticket.id) ?? null : null;
      return {
        sessionId: chat.id,
        label,
        hint: ticketTitle || undefined,
        detail: ticket
          ? formatEntityId(ticket.id, { taskKey: ticketKey })
          : undefined,
        keywords: [chat.label, ticket?.id ?? "", ticketKey ?? "", ticketTitle].join(" "),
        open: chat.status === "open",
        projectPath: chat.projectPath ?? null,
        ticketId: ticket?.id ?? null,
        ticketTitle,
        updatedAt: chat.updatedAt ?? null,
      };
    });
}
