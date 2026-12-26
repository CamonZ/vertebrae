import type { ReactNode } from "react";
import { flattenLocalChatTicketGroups, type LocalChatTicketGroup } from "../../utils/localChatSessionGroups";
import { formatEntityId } from "../shared/EntityId";
import { ticketKey } from "./historyReveal";

interface HistoryTicketGroupProps {
  projectId: string;
  group: LocalChatTicketGroup;
  rows: ReactNode[];
  expanded: boolean;
  onToggle: (key: string) => void;
}

export function HistoryTicketGroup({ projectId, group, rows, expanded, onToggle }: HistoryTicketGroupProps) {
  if (!group.ticketId) {
    return (
      <section className="hc-mini-history-group" aria-label="Other chats">
        <h3 className="hc-mini-history-group-title hc-mini-history-other-title">Other chats</h3>
        {rows}
      </section>
    );
  }

  const count = flattenLocalChatTicketGroups([group]).reduce((n, c) => n + c.sessions.length + (c.runs?.length ?? 0), 0);
  const levelPrefix = group.entityLevel ? `${group.entityLevel}: ` : "";
  const rowsId = `local-chat-ticket-${encodeURIComponent(projectId)}-${encodeURIComponent(group.id)}`;

  return (
    <section className="hc-mini-history-group" aria-label={`${group.label} conversations`}>
      <h3 className="hc-mini-history-group-title">
        <button
          type="button"
          className="hc-mini-history-ticket-toggle hc-mini-history-toggle"
          data-mini-history-toggle
          aria-label={group.label}
          title={`${levelPrefix}${group.label} · ${group.ticketId}`}
          aria-expanded={expanded}
          aria-controls={rowsId}
          onClick={() => { onToggle(ticketKey(projectId, group.id)); }}
        >
          <svg className="hc-mini-history-chevron" data-expanded={expanded || undefined} aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor">
            <path d="m6 4 4 4-4 4" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
          </svg>
          <span className="hc-mini-history-ticket-id">{formatEntityId(group.ticketId, { taskKey: group.ticketKey })}</span>
          <span className="hc-mini-history-ticket-label">{group.label !== group.ticketId ? group.label : (group.entityLevel ?? "Ticket")}</span>
          <span className="hc-mini-history-ticket-count" aria-hidden="true">{count}</span>
        </button>
      </h3>
      <div id={rowsId} className="hc-mini-history-ticket-rows" hidden={!expanded}>{expanded ? rows : null}</div>
    </section>
  );
}
