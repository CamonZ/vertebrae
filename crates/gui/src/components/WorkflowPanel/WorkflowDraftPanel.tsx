import { useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { commands } from "../../bindings";
import { usePipelineSummary } from "../../hooks/usePipelineSummary";
import { errorMessage, unwrapCommand } from "../../query";
import { useProjectQueryTarget, type ProjectTarget } from "../../query/projectTarget";
import { GLOBAL_ENTITY_PANEL_ID } from "../../stores/panels";
import { useUIStore } from "../../stores/uiStore";
import { Button } from "../atoms/Button";
import { DRAFT_CREATE_SHORTCUT, matchesExactChatShortcut, shortcutTooltip } from "../ChatWindow/chatShortcuts";
import { CloseIcon, FloatingDetailPanel, IconButton, WidePanelButton } from "../panels";
import { DiscardNotice } from "../TaskDetail/TaskDraftPanel";
import { draftEscape } from "../TaskDetail/taskDraft";
import { refreshWorkflowTopology } from "./useWorkflowEdits";
import {
  canCreateWorkflow,
  createWorkflowOptions,
  isWorkflowDraftTouched,
  newWorkflowFields,
  type WorkflowFields,
  type WorkflowPatch,
} from "./workflowFields";
import { WorkflowProperties } from "./WorkflowProperties";

interface WorkflowDraftPanelProps {
  factoryName: string | null;
  target: ProjectTarget;
  closing: boolean;
  onExitAnimationEnd: (event: { target: EventTarget; currentTarget: EventTarget }) => void;
  onClose: () => void;
}

const BARE_FIELD = "w-full bg-transparent p-0 text-[var(--color-fg)] placeholder:text-[var(--color-fg-faint)]";

export function WorkflowDraftPanel({ factoryName, target, closing, onExitAnimationEnd, onClose }: WorkflowDraftPanelProps) {
  const { scope } = useProjectQueryTarget(target);
  const { summary } = usePipelineSummary(target);
  const workflows = summary?.workflows;
  const initial = useMemo(() => newWorkflowFields(workflows ?? [], factoryName), [workflows, factoryName]);

  const [edited, setEdited] = useState<WorkflowPatch>({});
  const [confirming, setConfirming] = useState(false);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [nameMissing, setNameMissing] = useState(false);
  const nameRef = useRef<HTMLInputElement>(null);

  const fields: WorkflowFields = { ...initial, ...edited };
  const touched = isWorkflowDraftTouched(fields, initial);

  const edit = (patch: WorkflowPatch) => {
    setEdited((current) => ({ ...current, ...patch }));
    setConfirming(false);
  };

  const requestClose = () => {
    if (draftEscape(touched, confirming) === "close") onClose();
    else setConfirming(true);
  };

  const create = async () => {
    if (!canCreateWorkflow(fields)) {
      setNameMissing(true);
      nameRef.current?.focus();
      return;
    }

    if (!scope || creating) return;
    setCreating(true);
    setError(null);

    try {
      const id = await unwrapCommand(commands.createWorkflow(scope, createWorkflowOptions(fields)));
      await refreshWorkflowTopology(scope);
      useUIStore.getState().openWorkflow(id, target);
    } catch (cause) {
      setError(errorMessage(cause));
      setCreating(false);
    }
  };

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    void create();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLFormElement>) => {
    if (!matchesExactChatShortcut(event, DRAFT_CREATE_SHORTCUT)) return;
    event.preventDefault();
    void create();
  };

  return (
    <FloatingDetailPanel
      panelId={GLOBAL_ENTITY_PANEL_ID}
      widthStorageKey="global-entity-panel-width"
      className="workflow-atlas"
      closing={closing}
      onExitAnimationEnd={onExitAnimationEnd}
      onClose={requestClose}
      testId="workflow-draft-panel"
    >
      <div className="flex h-full min-h-0 flex-col">
        <header className="flex items-center gap-1 px-[var(--s-5)] pt-3">
          <span className="flex-1 text-secondary font-medium text-[var(--color-fg-mute)]">New workflow</span>
          <WidePanelButton />
          <IconButton onClick={requestClose} ariaLabel="Close draft">
            <CloseIcon />
          </IconButton>
        </header>

        {confirming && <DiscardNotice onDiscard={onClose} onKeep={() => { setConfirming(false); }} />}

        <form className="flex flex-1 flex-col gap-4 overflow-auto px-[var(--s-5)] pb-4 pt-2" onSubmit={onSubmit} onKeyDown={onKeyDown} aria-label="New workflow">
          <input
            autoFocus
            ref={nameRef}
            aria-label="Workflow name"
            data-testid="workflow-draft-name"
            aria-invalid={nameMissing}
            aria-describedby={nameMissing ? "workflow-name-missing" : undefined}
            data-focus-halo="none"
            value={fields.name}
            placeholder="Workflow name"
            onChange={(event) => { edit({ name: event.target.value }); setNameMissing(false); }}
            className={`${BARE_FIELD} font-sans text-lg font-semibold leading-snug`}
          />
          {nameMissing && <p id="workflow-name-missing" role="alert" className="-mt-3 text-meta text-[var(--color-err)]">Add a name to create the workflow</p>}

          <textarea
            aria-label="Description"
            data-focus-halo="none"
            rows={3}
            value={fields.description}
            placeholder="Add a description of what this workflow does…"
            onChange={(event) => { edit({ description: event.target.value }); }}
            className={`${BARE_FIELD} resize-none text-content leading-relaxed`}
          />

          <WorkflowProperties fields={fields} onChange={edit} />

          <p className="text-secondary text-[var(--color-fg-mute)]">Steps and routes are added once the workflow exists.</p>

          {error && <p role="alert" className="text-secondary text-[var(--color-err)]">{error}</p>}

          <div className="mt-auto flex items-center gap-2 pt-3">
            <span className="flex-1 text-meta text-[var(--color-fg-faint)]">⌘↵ to create · Esc to cancel</span>
            <Button type="button" size="sm" variant="ghost" onClick={requestClose}>Cancel</Button>
            <Button
              type="submit"
              size="sm"
              variant="primary"
              loading={creating}
              disabled={!canCreateWorkflow(fields)}
              title={shortcutTooltip("Create workflow", DRAFT_CREATE_SHORTCUT)}
              data-testid="workflow-draft-create"
            >
              Create workflow
            </Button>
          </div>
        </form>
      </div>
    </FloatingDetailPanel>
  );
}
