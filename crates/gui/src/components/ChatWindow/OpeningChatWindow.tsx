import { useEffect, useRef, useState } from "react";
import { paneAttributes } from "../../panes/paneAttributes";
import { useChatStore } from "../../stores/chatStore";
import { closeChatPane } from "../../hooks/useChatPaneManagement";
import { setOpeningDraft, useOpeningChats, type OpeningProgress, type OpeningStage } from "../../utils/openingChat";
import { ChatInput } from "../ChatInput";
import { Button } from "../atoms/Button";
import { EmptyState } from "../molecules/EmptyState";
import { PaneControls } from "./ChatHeader";
import { ChatEmptyState } from "./ChatMessages";
import { usePendingComposerFocus } from "./usePendingComposerFocus";

/** Most chats open sooner; saying more would only flicker. */
const PROGRESS_AFTER_MS = 500;
const GUIDANCE_AFTER_MS = 5000;

const STAGE_TEXT: Record<OpeningStage, string> = {
  review: "Finding the review's checkout…",
  project: "Finding the project…",
  checkout: "Finding the project's checkout…",
};

type Wait = "short" | "noticeable" | "long";

const waitSince = (since: number): Wait => {
  const waited = Date.now() - since;
  if (waited < PROGRESS_AFTER_MS) return "short";
  return waited < GUIDANCE_AFTER_MS ? "noticeable" : "long";
};

/** How long the lookup begun at `since` has taken, also when its tab was hidden meanwhile. */
function useWait(since: number | null): Wait {
  const [, setChecks] = useState(0);
  const wait = since === null ? "short" : waitSince(since);
  useEffect(() => {
    if (since === null || wait === "long") return;
    const next = wait === "short" ? PROGRESS_AFTER_MS : GUIDANCE_AFTER_MS;
    const timer = setTimeout(() => { setChecks((count) => count + 1); }, Math.max(0, since + next - Date.now()));
    return () => { clearTimeout(timer); };
  }, [since, wait]);
  return wait;
}

function trouble(progress: OpeningProgress, wait: Wait) {
  if (progress.kind === "failed") {
    return {
      title: "This chat could not be opened",
      description: "The project could not be looked up. Try again, or restart Vertebrae if this keeps happening.",
    };
  }
  if (wait !== "long") return null;
  return {
    title: "Opening is taking longer than usual",
    description: `${STAGE_TEXT[progress.stage]} You can keep waiting, or try again.`,
  };
}

/**
 * A new chat before its project and checkout are known. It can be written in,
 * but has no session to send from; the draft moves into the chat that replaces it.
 */
export function OpeningChatWindow({ paneId, closeChatPanel }: { paneId: string; closeChatPanel: () => void }) {
  const chat = useOpeningChats((state) => state.byPane[paneId]);
  const progress = chat?.progress;
  const wait = useWait(progress?.kind === "looking-up" ? progress.since : null);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const focusRevision = usePendingComposerFocus();
  const markComposerFocusHandled = useChatStore((state) => state.markComposerFocusHandled);

  useEffect(() => {
    if (focusRevision === null) return;
    inputRef.current?.focus();
    markComposerFocusHandled(focusRevision);
  }, [focusRevision, markComposerFocusHandled]);

  if (!chat || !progress) return null;
  const problem = trouble(progress, wait);
  const stageText = progress.kind === "looking-up" && wait === "noticeable" ? STAGE_TEXT[progress.stage] : null;

  return (
    <section className="hc-chat-pane" data-testid="opening-chat" aria-label="New Chat" aria-busy={progress.kind === "looking-up"}>
      <div className="flex h-full min-h-0 flex-col">
        <div className="hc-head">
          <div className="hc-head-top">
            <div className="hc-title">
              <span className="label">New Chat</span>
            </div>
            <PaneControls onClosePanel={closeChatPanel} />
          </div>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto p-4" role="status">
          {problem ? (
            <EmptyState
              className="h-full"
              title={problem.title}
              description={problem.description}
              action={
                <div className="flex flex-wrap justify-center gap-2">
                  <Button variant="primary" onClick={() => { chat.retry(); inputRef.current?.focus(); }}>Try again</Button>
                  <Button variant="ghost" onClick={() => { closeChatPane(paneId); }}>Close tab</Button>
                </div>
              }
            />
          ) : (
            <ChatEmptyState notice={stageText && <p className="text-content text-[var(--color-fg-soft)]">{stageText}</p>} />
          )}
        </div>
        <div className="hc-foot" {...paneAttributes("chat-composer", paneId)}>
          <div className="hc-foot-body">
            <ChatInput
              ref={inputRef}
              value={chat.draft}
              onChange={(draft) => { setOpeningDraft(paneId, draft); }}
              onSubmit={() => undefined}
              canSubmit={false}
              ariaLabel="Message"
              placeholder="Type a message to start..."
              buttonTitle="You can send once the chat is open"
              buttonAriaLabel="Start session"
              textareaTestId="opening-chat-composer"
              footerLeft=""
            />
          </div>
        </div>
      </div>
    </section>
  );
}
