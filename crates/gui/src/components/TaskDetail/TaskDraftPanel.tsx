import { useMemo, useRef, useState, type FormEvent, type KeyboardEvent } from "react";
import { commands, type Task } from "../../bindings";
import { errorMessage, queryClient, queryKeys, unwrapCommand } from "../../query";
import { useProjectQueryTarget, type ProjectTarget } from "../../query/projectTarget";
import { useTasks } from "../../hooks/useTasks";
import { useUIStore } from "../../stores/uiStore";
import { TASK_DETAIL_PANEL_ID } from "../../stores/panels";
import { DRAFT_CREATE_SHORTCUT, matchesExactChatShortcut, shortcutTooltip } from "../ChatWindow/chatShortcuts";
import { Button } from "../atoms/Button";
import { CloseIcon, FloatingDetailPanel, IconButton, WidePanelButton } from "../panels";
import { taskLevelName } from "../shared/TaskLevelLabel";
import { TaskPropertyRow, type ParentRef } from "./TaskPropertyRow";
import { canCreateDraft, draftEscape, draftFollowUp, isDraftTouched, newDraft, type TaskDraft } from "./taskDraft";

interface TaskDraftPanelProps {
  parentId: string | null;
  target: ProjectTarget;
  closing?: boolean;
  onExitAnimationEnd?: (event: { target: EventTarget; currentTarget: EventTarget }) => void;
  onClose: () => void;
}

const BARE_FIELD = "w-full bg-transparent p-0 text-[var(--color-fg)] placeholder:text-[var(--color-fg-faint)]";

function parentRef(tasks: readonly Task[], parentId: string | null): ParentRef | null {
  const parent = tasks.find((task) => task.id === parentId);
  return parent ? { id: parent.id, title: parent.title, level: parent.level } : null;
}

export function DiscardNotice({ onDiscard, onKeep }: { onDiscard: () => void; onKeep: () => void }) {
  return (
    <div role="status" className="mx-4 mt-3 flex items-center gap-3 rounded-[var(--radius-md)] bg-[var(--color-bg-2)] px-3 py-2 text-secondary text-[var(--color-fg-soft)]">
      <span className="flex-1">This draft has unsaved changes. Press Esc again to discard it.</span>
      <Button size="sm" variant="ghost" onClick={onKeep}>Keep editing</Button>
      <Button size="sm" variant="secondary" onClick={onDiscard}>Discard</Button>
    </div>
  );
}

export function TaskDraftPanel({ parentId, target, closing = false, onExitAnimationEnd, onClose }: TaskDraftPanelProps) {
  const { scope } = useProjectQueryTarget(target);
  const { tasks } = useTasks(undefined, { target });
  const openTask = useUIStore((state) => state.openTask);
  const initial = useMemo(() => newDraft(parentId), [parentId]);
  const [draft, setDraft] = useState<TaskDraft>(initial);
  const [confirming, setConfirming] = useState(false);
  const [creating, setCreating] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [titleMissing, setTitleMissing] = useState(false);
  const titleRef = useRef<HTMLInputElement>(null);

  const touched = isDraftTouched(draft, initial);
  const noun = taskLevelName(draft.level).toLowerCase();
  const edit = (patch: Partial<TaskDraft>) => { setDraft((current) => ({ ...current, ...patch })); setConfirming(false); };

  const requestClose = () => {
    if (draftEscape(touched, confirming) === "close") onClose();
    else setConfirming(true);
  };

  const create = async () => {
    if (!canCreateDraft(draft)) {
      setTitleMissing(true);
      titleRef.current?.focus();
      return;
    }

    if (!scope || creating) return;
    setCreating(true);
    setError(null);

    try {
      const id = await unwrapCommand(commands.createTask(scope, draft.title.trim(), draft.description.trim() || null, draft.level, draft.parentId));
      const followUp = draftFollowUp(draft);
      if (followUp) await unwrapCommand(commands.updateTask(scope, id, followUp));

      void queryClient.invalidateQueries({ queryKey: queryKeys.tasks.lists(scope) });
      openTask(id, target);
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
      panelId={TASK_DETAIL_PANEL_ID}
      widthStorageKey="task-detail-panel-width"
      closing={closing}
      {...(onExitAnimationEnd ? { onExitAnimationEnd } : {})}
      onClose={requestClose}
      isOpen={!closing}
      className="tasks-v2"
      testId="task-draft-panel"
    >
      <div className="tasks-v2-detail-shell">
        <header className="flex items-center gap-1 px-[var(--s-5)] pt-3">
          <span className="flex-1 text-secondary font-medium text-[var(--color-fg-mute)]">New {noun}</span>
          <WidePanelButton />
          <IconButton onClick={requestClose} ariaLabel="Close draft">
            <CloseIcon />
          </IconButton>
        </header>

        {confirming && <DiscardNotice onDiscard={onClose} onKeep={() => { setConfirming(false); }} />}

        <form className="t-detail-body flex flex-1 flex-col gap-3 overflow-auto px-[var(--s-5)] pb-4 pt-2" onSubmit={onSubmit} onKeyDown={onKeyDown} aria-label={`New ${noun}`}>
          <input
            autoFocus
            ref={titleRef}
            aria-label="Title"
            aria-invalid={titleMissing}
            aria-describedby={titleMissing ? "draft-title-missing" : undefined}
            data-focus-halo="none"
            value={draft.title}
            placeholder={`${taskLevelName(draft.level)} title`}
            onChange={(event) => { edit({ title: event.target.value }); setTitleMissing(false); }}
            className={`${BARE_FIELD} font-sans text-lg font-semibold leading-snug`}
          />
          {titleMissing && <p id="draft-title-missing" role="alert" className="-mt-2 text-meta text-[var(--color-err)]">Add a title to create the {noun}</p>}

          <TaskPropertyRow
            values={{ level: draft.level, priority: draft.priority, parent: parentRef(tasks, draft.parentId), tags: draft.tags }}
            tasks={tasks}
            onLevel={(level) => { edit({ level }); }}
            onPriority={(priority) => { edit({ priority }); }}
            onParent={(parentId) => { edit({ parentId }); }}
            onTags={(tags) => { edit({ tags }); }}
          />

          <textarea
            aria-label="Description"
            data-focus-halo="none"
            rows={8}
            value={draft.description}
            placeholder="Add description…"
            onChange={(event) => { edit({ description: event.target.value }); }}
            className={`${BARE_FIELD} resize-none text-content leading-relaxed`}
          />

          {error && <p role="alert" className="text-secondary text-[var(--color-err)]">{error}</p>}

          <div className="mt-auto flex items-center gap-2 pt-3">
            <span className="flex-1 text-meta text-[var(--color-fg-faint)]">⌘↵ to create · Esc to cancel</span>
            <Button type="button" size="sm" variant="ghost" onClick={requestClose}>Cancel</Button>
            <Button
              type="submit"
              size="sm"
              variant="primary"
              loading={creating}
              disabled={!canCreateDraft(draft)}
              title={shortcutTooltip(`Create ${noun}`, DRAFT_CREATE_SHORTCUT)}
            >
              Create {noun}
            </Button>
          </div>
        </form>
      </div>
    </FloatingDetailPanel>
  );
}
