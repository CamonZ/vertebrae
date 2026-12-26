import type { ReactNode } from "react";
import type { AssociationRecord } from "../../hooks/useChatAssociation";
import { useTask } from "../../hooks/useTask";
import { useProjectQueryTarget } from "../../query/projectTarget";
import { formatEntityId } from "../shared/EntityId";
import { VtbEntityMarkdownLink } from "../shared/VtbEntityLink";
import { parseVtbEntityHref, type VtbEntityTarget } from "../shared/vtbEntityLinkTarget";
import { ConversationVtbEntityScopeProvider, useVtbEntityTarget } from "../shared/vtbEntityScope";
import { ChatAssociation } from "./ChatAssociation";

interface GateChatContextProps {
  association: {
    record: AssociationRecord;
    diagnostic: string | null;
    correct: (ticketId: string) => Promise<void>;
  };
  projectPath: string | null;
  providerLabel: string;
  modelLabel: string;
}

function EntityLink({ target, savedTitle }: { target: VtbEntityTarget; savedTitle: string | null }): ReactNode {
  const { canQuery, scope } = useProjectQueryTarget(useVtbEntityTarget());
  const { task } = useTask(canQuery ? target.id : null, scope);

  return (
    <VtbEntityMarkdownLink target={target}>
      {task?.title ?? savedTitle ?? formatEntityId(target.id, { taskKey: task?.key })}
    </VtbEntityMarkdownLink>
  );
}

function LinkedEntity({ record }: { record: AssociationRecord }): ReactNode {
  const target = record.ticketId
    ? parseVtbEntityHref(`vtb://${record.entityLevel ?? "ticket"}/${record.ticketId}`)
    : null;

  if (target) return <EntityLink target={target} savedTitle={record.ticketTitle} />;

  return record.entitySource === "run" ? (
    <span role="status" className="text-[var(--color-warn)]">
      Couldn’t link this run’s epic, ticket or task
    </span>
  ) : (
    <span>Not linked to an epic, ticket or task</span>
  );
}

export function GateChatContext({
  association,
  projectPath,
  providerLabel,
  modelLabel,
}: GateChatContextProps): ReactNode {
  return (
    <div data-testid="gate-chat-context" className="flex flex-wrap items-center gap-x-3 gap-y-1">
      <div className="flex min-w-0 items-center gap-1">
        <ConversationVtbEntityScopeProvider projectPath={projectPath}>
          <LinkedEntity record={association.record} />
        </ConversationVtbEntityScopeProvider>

        <ChatAssociation
          linked={association.record.ticketId !== null}
          diagnostic={association.diagnostic}
          onCorrect={association.correct}
        />
      </div>

      <span data-testid="gate-chat-model">
        {providerLabel} · {modelLabel}
      </span>
    </div>
  );
}
