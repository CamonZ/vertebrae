import { useState, type ReactNode } from "react";
import { GLOBAL_ENTITY_PANEL_ID } from "../../stores/panels";
import { Button } from "../atoms/Button";
import { DiscardNotice } from "../TaskDetail/TaskDraftPanel";
import { draftEscape } from "../TaskDetail/taskDraft";
import { DraftForm, DraftSubmit, type DraftSubmitProps } from "./DraftForm";
import { FloatingDetailPanel } from "./FloatingDetailPanel";
import { IconButton } from "./IconButton";
import { CloseIcon } from "./PanelIcons";
import { WidePanelButton } from "./WidePanelButton";

export interface DraftPanelExit {
  closing: boolean;
  onExitAnimationEnd: (event: { target: EventTarget; currentTarget: EventTarget }) => void;
  onClose: () => void;
}

interface DraftPanelProps {
  exit: Pick<DraftPanelExit, "closing" | "onExitAnimationEnd">;
  draft: object;
  touched: boolean;
  heading: (requestLeave: () => void) => ReactNode;
  formLabel: string;
  submit: (DraftSubmitProps & { hint: string }) | null;
  closeLabel?: string;
  formError?: string | null;
  className?: string;
  testId: string;
  formTestId?: string;
  onSubmit: () => void;
  onLeave: () => void;
  onClose?: () => void;
  children: ReactNode;
}

interface DraftFooterProps {
  submit: DraftSubmitProps & { hint: string };
  error: string | null | undefined;
  onCancel: () => void;
}

function DraftFooter({ submit: { hint, ...submit }, error, onCancel }: DraftFooterProps) {
  return (
    <div className="flex items-center gap-2 border-t border-[var(--color-line)] px-[var(--s-5)] py-3">
      <span className="min-w-0 flex-1 truncate text-meta text-[var(--color-fg-faint)]">{hint}</span>
      {error && <span role="alert" title={error} className="min-w-0 truncate text-secondary text-[var(--color-err)]">{error}</span>}
      <Button type="button" size="sm" variant="ghost" onClick={onCancel}>Cancel</Button>
      <DraftSubmit {...submit} size="sm" />
    </div>
  );
}

export function DraftPanel({
  exit,
  draft,
  touched,
  heading,
  formLabel,
  submit,
  closeLabel = "Close draft",
  formError,
  className = "",
  testId,
  formTestId,
  onSubmit,
  onLeave,
  onClose,
  children,
}: DraftPanelProps) {
  const [draftToDiscard, setDraftToDiscard] = useState<object | null>(null);
  const confirming = draftToDiscard === draft;

  const requestLeave = () => {
    if (draftEscape(touched, confirming) === "close") onLeave();
    else setDraftToDiscard(draft);
  };

  const submitDraft = () => {
    setDraftToDiscard(null);
    onSubmit();
  };

  return (
    <FloatingDetailPanel
      panelId={GLOBAL_ENTITY_PANEL_ID}
      widthStorageKey="global-entity-panel-width"
      className={className}
      closing={exit.closing}
      onExitAnimationEnd={exit.onExitAnimationEnd}
      onClose={requestLeave}
      testId={testId}
    >
      <div className="flex h-full min-h-0 flex-col">
        <header className="flex items-center gap-1 px-[var(--s-5)] pt-3">
          {heading(requestLeave)}
          <WidePanelButton />
          <IconButton onClick={onClose ?? requestLeave} ariaLabel={closeLabel}>
            <CloseIcon />
          </IconButton>
        </header>

        {confirming && <DiscardNotice onDiscard={onLeave} onKeep={() => { setDraftToDiscard(null); }} />}

        <DraftForm label={formLabel} className="relative flex min-h-0 flex-1 flex-col" testId={formTestId} onSubmit={submitDraft}>
          <div className="flex-1 overflow-auto px-[var(--s-5)] pb-4 pt-2">{children}</div>

          {submit && <DraftFooter submit={submit} error={formError} onCancel={requestLeave} />}
        </DraftForm>
      </div>
    </FloatingDetailPanel>
  );
}
