import type { ProjectScope } from "../bindings";
import { isLocalPane, isRunPane, type ChatPane } from "./chatWorkspace";

/** A chat that a person writes in. */
export interface InteractiveConversation {
  kind: "interactive";
  sessionId: string;
}

/** A TaskRun, whose steps hold their own conversations. Nobody writes in it. */
export interface AutomatedConversation {
  kind: "automated";
  scope: ProjectScope;
  taskId: string;
  runId: string;
}

export type Conversation = InteractiveConversation | AutomatedConversation;

/**
 * The conversation a pane shows. None while a new chat is opening, or for a
 * run whose project is not known. A run pane without a project follows the
 * selected one.
 */
export function paneConversation(
  pane: ChatPane,
  selected: ProjectScope | null
): Conversation | null {
  if (isLocalPane(pane))
    return { kind: "interactive", sessionId: pane.sessionId };
  if (!isRunPane(pane)) return null;

  const scope = pane.scope ?? selected;
  return (
    scope && {
      kind: "automated",
      scope,
      taskId: pane.taskId,
      runId: pane.runId,
    }
  );
}
