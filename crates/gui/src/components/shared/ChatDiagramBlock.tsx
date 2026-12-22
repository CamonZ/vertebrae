import { scopeForProjectPath } from "../../query/savedProjects";
import { useContext, useRef, useState, type ReactNode } from "react";
import type {
  Artifact,
  CommandError,
  ProjectScope,
  Result,
} from "../../bindings";
import { errorMessage, unwrapCommand } from "../../query";
import { queryClient } from "../../query/queryClient";
import { queryKeys } from "../../query/queryKeys";
import {
  isCurrentProjectScopeGeneration,
  useProjectScopeGeneration,
  useSelectedProjectScope,
} from "../../stores/projectSelection";
import { useChatStore } from "../../stores/chatStore";
import { readRecord } from "../../hooks/useChatAssociation";
import { ChatSessionContext } from "../thread/toolChange/ChatSessionContext";
import { VtbEntityMarkdownLink } from "./VtbEntityLink";
import { parseVtbEntityHref } from "./vtbEntityLinkTarget";
import { diagramFillClass, useDiagramBox } from "./diagramBox";

export type SaveDiagram = (
  body: string,
  ticketId: string,
  scope: ProjectScope
) => Promise<Result<Artifact, CommandError>>;

interface ChatDiagramBlockProps {
  source: string;
  /** Offer saving only for a source that renders. */
  valid: boolean;
  save: SaveDiagram;
  testId: string;
  /** The rendered diagram; replaced by the saved artifact's embedding link. */
  children: ReactNode;
}

type SaveState =
  | { status: "idle" }
  | { status: "saving" }
  | { status: "saved"; artifact: Artifact }
  | { status: "error"; message: string };

/**
 * A chat diagram fence with a Save as artifact action when the chat is
 * associated with a ticket. Saving is retired across project switches and
 * resets when the conversation's ticket changes.
 */
export function ChatDiagramBlock(props: ChatDiagramBlockProps) {
  const scope = useSelectedProjectScope();
  const viewGeneration = useProjectScopeGeneration();
  const sessionId = useContext(ChatSessionContext);
  const association = useChatStore((state) =>
    sessionId ? state.sessions[sessionId]?.association : null
  );
  const projectPath = useChatStore((state) =>
    sessionId ? state.sessions[sessionId]?.projectPath : null
  );
  const record = readRecord(association);
  const ticketId =
    (record.entityLevel ?? "ticket") === "ticket" ? record.ticketId : null;
  return (
    <ScopedDiagramBlock
      key={JSON.stringify([viewGeneration, projectPath, ticketId])}
      {...props}
      scope={scope}
      projectPath={projectPath}
      viewGeneration={viewGeneration}
      ticketId={ticketId}
    />
  );
}

function ScopedDiagramBlock({
  source,
  valid,
  save: saveCommand,
  testId,
  children,
  scope,
  viewGeneration,
  projectPath,
  ticketId,
}: ChatDiagramBlockProps & {
  viewGeneration: number;
  scope: ProjectScope | null;
  projectPath?: string | null;
  ticketId: string | null;
}) {
  const [save, setSave] = useState<SaveState>({ status: "idle" });
  const saving = useRef(false);
  const box = useDiagramBox();

  async function saveArtifact() {
    if (!ticketId || !scope || saving.current) return;
    saving.current = true;
    setSave({ status: "saving" });
    try {
      const owner = projectPath
        ? await scopeForProjectPath(scope, projectPath)
        : scope;
      if (!isCurrentProjectScopeGeneration(viewGeneration)) return;
      const artifact = await unwrapCommand(
        saveCommand(source, ticketId, owner)
      );
      if (!isCurrentProjectScopeGeneration(viewGeneration)) return;
      // Seed links with the returned attachment before realtime delivery.
      queryClient.setQueryData<Artifact[]>(
        queryKeys.artifacts.presentations(owner),
        (items = []) => [
          ...items.filter((item) => item.id !== artifact.id),
          artifact,
        ]
      );
      void queryClient.invalidateQueries({
        queryKey: queryKeys.artifacts.task(owner, ticketId),
      });
      setSave({ status: "saved", artifact });
    } catch (error) {
      if (isCurrentProjectScopeGeneration(viewGeneration))
        setSave({ status: "error", message: errorMessage(error) });
    } finally {
      saving.current = false;
    }
  }

  const target =
    save.status === "saved"
      ? parseVtbEntityHref(`vtb://artifact/${save.artifact.id}`)
      : null;
  return (
    // The enclosing DiagramFrame draws the block's border and chrome.
    <div
      className={`min-w-0 max-w-full overflow-hidden p-3 whitespace-normal ${diagramFillClass(box)}`}
      data-testid={testId}
    >
      {!target && children}
      {valid &&
        scope &&
        ticketId &&
        (target ? (
          <VtbEntityMarkdownLink target={target}>
            Saved artifact
          </VtbEntityMarkdownLink>
        ) : (
          <button
            type="button"
            className="mt-2 shrink-0 self-start rounded-[var(--radius-md)] border border-border px-2 py-1 text-content text-accent disabled:opacity-50"
            disabled={save.status === "saving"}
            onClick={() => void saveArtifact()}
          >
            {save.status === "saving" ? "Saving…" : "Save as artifact"}
          </button>
        ))}
      {save.status === "error" && (
        <div role="alert">Unable to save artifact: {save.message}</div>
      )}
    </div>
  );
}
