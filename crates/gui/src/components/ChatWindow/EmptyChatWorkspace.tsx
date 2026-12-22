import { useContext } from "react";
import { paneAttributes, paneEntry } from "../../panes/paneAttributes";
import { Button } from "../atoms/Button";
import { EmptyState } from "../molecules/EmptyState";
import { PaneControls, useWorkspaceActions } from "./ChatHeader";
import { CONVERSATION_TAB_ACTIONS } from "./chatShortcuts";
import { WorkspaceChromeContext } from "./WorkspaceChromeContext";

interface EmptyChatWorkspaceProps {
  onClosePanel: () => void;
  onNewConversation: () => void;
}

export function EmptyChatWorkspace({ onClosePanel, onNewConversation }: EmptyChatWorkspaceProps) {
  const chrome = useContext(WorkspaceChromeContext);
  const workspaceActions = useWorkspaceActions();
  const { label, shortcut } = CONVERSATION_TAB_ACTIONS.open;
  const listShown = chrome?.expanded && chrome.historyVisible;

  return (
    <section {...paneAttributes("chat-composer", "empty")} className="hc-empty-workspace" aria-label="No conversation open" data-testid="chat-empty-workspace">
      <div className="hc-head">
        <div className="hc-head-top justify-end">
          <PaneControls leading={workspaceActions} onClosePanel={onClosePanel} />
        </div>
      </div>

      <EmptyState
        className="flex-1"
        title="No conversation open"
        description={listShown ? "Pick one from the list, or start a new one." : "Pick one from your history, or start a new one."}
        action={
          <div className="flex flex-wrap justify-center gap-2">
            <Button {...paneEntry} variant="primary" iconRight={shortcut && <kbd>{shortcut}</kbd>} onClick={onNewConversation}>
              {label}
            </Button>
            {!listShown && (
              <Button variant="ghost" onClick={chrome?.onToggleHistory}>
                Show conversations
              </Button>
            )}
          </div>
        }
      />
    </section>
  );
}
