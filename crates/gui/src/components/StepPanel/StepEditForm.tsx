import { useState, type FormEvent, type KeyboardEvent } from "react";
import { commands, type ProjectScope, type Step } from "../../bindings";
import { OWNS_ESCAPE_ATTRIBUTE } from "../../hooks/useGlassPanel";
import { unwrapCommand } from "../../query";
import { Button } from "../atoms/Button";
import { DRAFT_CREATE_SHORTCUT, matchesExactChatShortcut, shortcutTooltip } from "../ChatWindow/chatShortcuts";
import { draftFromStep, updateStepOptions, type StepDraft } from "./stepDraft";
import { StepForm } from "./StepForm";
import type { StepGraph } from "./stepGraph";
import { useStepSubmit } from "./useStepSubmit";

interface StepEditFormProps {
  step: Step & { id: string };
  graph: StepGraph;
  scope: ProjectScope;
  onSaved: () => Promise<void> | void;
  onCancel: () => void;
}

export function StepEditForm({ step, graph, scope, onSaved, onCancel }: StepEditFormProps) {
  const [draft, setDraft] = useState<StepDraft>(() => draftFromStep(step));

  const { fieldsRef, errors, formError, busy, submit } = useStepSubmit(draft, updateStepOptions(draft, step, graph), async (options) => {
    await unwrapCommand(commands.updateStep(options, scope));
    await onSaved();
  });

  const onSubmit = (event: FormEvent) => {
    event.preventDefault();
    void submit();
  };

  const onKeyDown = (event: KeyboardEvent<HTMLFormElement>) => {
    if (event.defaultPrevented) return;

    if (event.key === "Escape") {
      event.preventDefault();
      onCancel();
    } else if (matchesExactChatShortcut(event, DRAFT_CREATE_SHORTCUT)) {
      event.preventDefault();
      void submit();
    }
  };

  return (
    <form {...{ [OWNS_ESCAPE_ATTRIBUTE]: "" }} className="relative flex min-h-0 flex-1 flex-col" data-testid="step-editor" aria-label={`Edit ${step.name}`} onSubmit={onSubmit} onKeyDown={onKeyDown}>
      <div ref={fieldsRef} className="flex-1 overflow-auto px-[var(--s-5)] pb-4 pt-3">
        <StepForm draft={draft} errors={errors} graph={graph} typeEditable={false} onChange={setDraft} />
      </div>

      <div className="flex items-center gap-2 border-t border-[var(--color-line)] px-[var(--s-5)] py-3">
        <span className="min-w-0 flex-1 truncate text-meta text-[var(--color-fg-faint)]">⌘↵ to save · Esc to cancel</span>
        {formError && <span role="alert" title={formError} className="min-w-0 truncate text-secondary text-[var(--color-err)]">{formError}</span>}
        <Button type="button" size="sm" variant="ghost" onClick={onCancel}>Cancel</Button>
        <Button type="submit" size="sm" variant="primary" loading={busy} disabled={draft.name.trim() === ""} title={shortcutTooltip("Save step", DRAFT_CREATE_SHORTCUT)}>
          Save step
        </Button>
      </div>
    </form>
  );
}
