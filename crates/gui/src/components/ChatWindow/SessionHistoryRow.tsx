import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";
import { listRow, rowTargetMark } from "../../panes/rows";
import { localChatSessionDisplayTitle } from "../../utils/localChatSessionGroups";
import type { ThinkingIndicatorStyle } from "../../stores/preferencesStore";
import { formatRelative } from "../../utils/formatRelative";
import { SessionAgents, SessionAttentionDot, HarnessBadge, SessionActivityBadge } from "./MiniSessionRow";
import { CatalogSaveWarning } from "./CatalogSaveWarning";
import { ConversationAssociations } from "./ConversationAssociations";
import { SessionDeleteButton } from "./SessionDeleteButton";
import type { SpawnOutlineItem } from "./sessionListUtils";

export type LocalChatSessionActivity = "thinking" | "compacting" | "stopping";

export interface SessionHistoryRowContext {
  activeProviderThreadId?: string | null | undefined;
  completedSessionIds?: ReadonlySet<string> | undefined;
  spawnOutlineBySessionId: Map<string, SpawnOutlineItem[]>;
  activityBySessionId?: ReadonlyMap<string, LocalChatSessionActivity> | undefined;
  thinkingIndicatorStyle: ThinkingIndicatorStyle;
  onFocusSession: (sessionId: string) => void;
  onSelect: (sessionId: string) => void | Promise<void>;
  onSelectAgent?: ((parentSessionId: string, agent: SpawnOutlineItem) => void | Promise<void>) | undefined;
  onDelete: (sessionId: string) => void | Promise<void>;
}

interface SessionHistoryRowProps extends SessionHistoryRowContext {
  session: LocalChatSessionSummary;
  isActive: boolean;
  ticketShown: boolean;
  projectLabel: string | null;
}

const miniThreadAge = (updatedAt: string) => {
  const rel = formatRelative(updatedAt);
  return rel === "Just now" ? "now" : rel.replace(/ ago$/, "");
};

interface SessionRowDetailsProps extends Pick<SessionHistoryRowProps, "session" | "ticketShown" | "thinkingIndicatorStyle" | "onDelete"> {
  title: string;
  activity: LocalChatSessionActivity | undefined;
  completed: boolean;
}

function SessionRowDetails({ session, title, activity, completed, ticketShown, thinkingIndicatorStyle, onDelete }: SessionRowDetailsProps) {
  const age = miniThreadAge(session.updatedAt);

  return (
    <div className="hc-mini-history-secondary">
      <SessionAttentionDot sessionId={session.id} title={title} />
      {activity ? <SessionActivityBadge activity={activity} style={thinkingIndicatorStyle} /> : null}
      <CatalogSaveWarning sessionId={session.id} />
      <div className="hc-mini-history-row-actions">
        {!activity && <HarnessBadge harness={session.harness} />}
        <ConversationAssociations session={session} completed={completed} hideTicket={ticketShown} />
        <SessionDeleteButton label={title} onClick={() => void onDelete(session.id)} dataMiniDelete />
      </div>
      {age && <time className="meta" dateTime={session.updatedAt} title={session.updatedAt}>{age}</time>}
    </div>
  );
}

export function SessionHistoryRow({
  session,
  isActive,
  ticketShown,
  projectLabel,
  activeProviderThreadId,
  completedSessionIds,
  spawnOutlineBySessionId,
  activityBySessionId,
  thinkingIndicatorStyle,
  onFocusSession,
  onSelect,
  onSelectAgent,
  onDelete,
}: SessionHistoryRowProps) {
  const title = localChatSessionDisplayTitle({ title: session.title ?? null, label: session.label });
  const activity = activityBySessionId?.get(session.id);
  const completed = completedSessionIds?.has(session.id) ?? false;
  const openLabel = `Open local chat ${title}${projectLabel ? ` in ${projectLabel}` : ""}`;

  return (
    <>
      <div {...listRow(session.id)} className="hc-mini-history-row" data-active={isActive || undefined} data-completed={completed || undefined} data-activity={activity}>
        <div className="hc-mini-history-entry">
          <button
            type="button"
            {...rowTargetMark}
            className="hc-mini-history-open"
            data-history-session={session.id}
            onFocus={() => { onFocusSession(session.id); }}
            onClick={() => void onSelect(session.id)}
            title={openLabel}
            aria-label={openLabel}
            aria-current={isActive ? "true" : undefined}
          >
            <span className="label">{title}</span>
          </button>
          <SessionRowDetails
            session={session}
            title={title}
            activity={activity}
            completed={completed}
            ticketShown={ticketShown}
            thinkingIndicatorStyle={thinkingIndicatorStyle}
            onDelete={onDelete}
          />
        </div>
      </div>
      <SessionAgents
        sessionId={session.id}
        title={title}
        spawnOutline={spawnOutlineBySessionId.get(session.id) ?? []}
        activeProviderThreadId={activeProviderThreadId}
        thinkingIndicatorStyle={thinkingIndicatorStyle}
        onSelect={onSelect}
        onSelectAgent={onSelectAgent}
      />
    </>
  );
}
