import { useMemo, useState, type ReactNode } from "react";
import type { ProjectScope, Section, SectionType, Task } from "../../bindings";
import { OverflowMenu, type OverflowMenuItem } from "../molecules/OverflowMenu";
import { FieldLabel } from "./FieldLabel";
import { InlineEditField } from "./InlineEditField";
import {
  SECTION_KINDS,
  absentKinds,
  criterionStatus,
  groupSections,
  swapTarget,
  type MoveDirection,
  type SectionKind,
} from "./sectionsModel";
import { useSectionEdits, type SectionEdits } from "./useSectionEdits";

interface RecordSpecProps {
  task: Task;
  scope: ProjectScope;
  onDescriptionChange: (value: string) => Promise<void>;
  onSectionsChanged: () => void;
  moreAddItems?: readonly OverflowMenuItem[];
  children?: ReactNode;
}

function Prose({ value }: { value: string }) {
  return <p className="t-prose whitespace-pre-wrap text-[var(--color-fg-soft)]">{value}</p>;
}

function RowAction({
  label,
  disabled = false,
  onClick,
  children,
}: {
  label: string;
  disabled?: boolean;
  onClick: () => void;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onClick}
      className="inline-flex h-6 w-6 cursor-pointer items-center justify-center rounded-[var(--radius-md)] text-[var(--color-fg-mute)] hover:bg-[var(--color-bg-2)] hover:text-[var(--color-fg)] disabled:cursor-default disabled:opacity-30"
    >
      <svg className="h-3.5 w-3.5" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
        {children}
      </svg>
    </button>
  );
}

const STROKE = { strokeLinecap: "round", strokeLinejoin: "round", strokeWidth: 2 } as const;

function DoneToggle({ kind, section, onToggle }: { kind: SectionKind; section: Section; onToggle: () => void }) {
  const status = criterionStatus(section);
  const done = status === "met";
  const tone = done
    ? "border-[var(--color-fg-mute)] bg-[var(--color-fg-mute)] text-[var(--color-bg)]"
    : status === "not_met"
      ? "border-[var(--color-err)] bg-[var(--color-err-wash)] text-[var(--color-err)]"
      : "border-[var(--color-line-strong)] text-transparent hover:border-[var(--color-fg-mute)]";

  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={done}
      aria-label={`${done ? "Mark not done" : "Mark done"}: ${kind.noun} “${section.content}”`}
      onClick={onToggle}
      className={`mt-1 flex h-4 w-4 flex-shrink-0 cursor-pointer items-center justify-center rounded-[var(--radius-mark)] border ${tone}`}
    >
      <svg className="h-3 w-3" fill="none" stroke="currentColor" viewBox="0 0 24 24" aria-hidden="true">
        <path {...STROKE} strokeWidth={2.5} d={status === "not_met" ? "M6 18L18 6M6 6l12 12" : "M5 13l4 4L19 7"} />
      </svg>
    </button>
  );
}

function ListItem({
  kind,
  section,
  items,
  index,
  edits,
}: {
  kind: SectionKind;
  section: Section;
  items: readonly Section[];
  index: number;
  edits: SectionEdits;
}) {
  const done = section.done === true;

  const move = (direction: MoveDirection) => {
    const pair = swapTarget(items, index, direction);
    if (pair) edits.move(kind, pair);
  };

  return (
    <li className="group/item flex items-start gap-2" data-testid={`section-item-${kind.type}`}>
      {kind.shape === "checklist" ? (
        <DoneToggle kind={kind} section={section} onToggle={() => { edits.toggle(section); }} />
      ) : (
        <span className="mt-2.5 h-1.5 w-1.5 flex-shrink-0 rounded-full bg-[var(--color-fg-faint)]" aria-hidden="true" />
      )}

      <div className="flex min-w-0 flex-1 items-start gap-1">
        <InlineEditField
          label={`${kind.noun} ${String(index + 1)}`}
          value={section.content}
          allowEmpty={false}
          onSave={(content) => edits.save(kind, section, content)}
          renderDisplay={(value) => (
            <span className={`text-content ${done ? "text-[var(--color-fg-mute)] line-through" : "text-[var(--color-fg-soft)]"}`}>
              {value}
            </span>
          )}
        />

        <div className="flex flex-shrink-0 items-center opacity-0 transition-opacity group-focus-within/item:opacity-100 group-hover/item:opacity-100 group-has-[input]/item:hidden">
          <RowAction label={`Move ${kind.noun} up`} disabled={index === 0} onClick={() => { move(-1); }}>
            <path {...STROKE} d="M5 15l7-7 7 7" />
          </RowAction>
          <RowAction label={`Move ${kind.noun} down`} disabled={index === items.length - 1} onClick={() => { move(1); }}>
            <path {...STROKE} d="M19 9l-7 7-7-7" />
          </RowAction>
          <RowAction label={`Remove ${kind.noun}`} onClick={() => { edits.remove(kind, section); }}>
            <path {...STROKE} d="M6 18L18 6M6 6l12 12" />
          </RowAction>
        </div>
      </div>
    </li>
  );
}

function ListSection({
  kind,
  items,
  adding,
  edits,
  onAddDone,
}: {
  kind: SectionKind;
  items: readonly Section[];
  adding: boolean;
  edits: SectionEdits;
  onAddDone: () => void;
}) {
  const met = items.filter((item) => item.done === true).length;
  const meta = kind.type === "testing_criterion" && items.length > 0 ? `${String(met)}/${String(items.length)} met` : undefined;

  return (
    <section className="space-y-1" data-testid={`section-group-${kind.type}`}>
      <FieldLabel meta={meta}>{kind.label}</FieldLabel>

      {items.length > 0 && (
        <ul className="space-y-0.5">
          {items.map((section, index) => (
            <ListItem key={`${section.type}-${String(section.order)}`} kind={kind} section={section} items={items} index={index} edits={edits} />
          ))}
        </ul>
      )}

      <div className="pl-6">
        <InlineEditField
          label={`New ${kind.noun}`}
          value=""
          placeholder={`Add ${kind.noun}`}
          allowEmpty={false}
          clearOnSave
          startInEditMode={adding}
          onCancel={onAddDone}
          onSave={(content) => edits.add(kind, content)}
        />
      </div>
    </section>
  );
}

function TextSection({
  kind,
  section,
  adding,
  edits,
  onAddDone,
}: {
  kind: SectionKind;
  section: Section | null;
  adding: boolean;
  edits: SectionEdits;
  onAddDone: () => void;
}) {
  return (
    <section className="space-y-1" data-testid={`section-group-${kind.type}`}>
      <FieldLabel>{kind.label}</FieldLabel>
      <InlineEditField
        label={kind.label}
        value={section?.content ?? ""}
        placeholder={`Add ${kind.noun}`}
        multiline
        rows={3}
        startInEditMode={adding && section === null}
        onCancel={onAddDone}
        {...(section ? { onDelete: () => { edits.remove(kind, section); } } : {})}
        onSave={async (content) => {
          await edits.save(kind, section, content);
          onAddDone();
        }}
        renderDisplay={(value) => <Prose value={value} />}
      />
    </section>
  );
}

function RemovedNotice({ noun, onUndo, onDismiss }: { noun: string; onUndo: () => void; onDismiss: () => void }) {
  return (
    <div role="status" className="flex items-center gap-3 rounded-[var(--radius-md)] bg-[var(--color-bg-2)] px-3 py-1.5 text-secondary text-[var(--color-fg-soft)]">
      <span className="flex-1">Removed {noun}</span>
      <button type="button" onClick={onUndo} className="cursor-pointer font-medium text-[var(--color-accent)] hover:underline">
        Undo
      </button>
      <button type="button" onClick={onDismiss} aria-label="Dismiss" className="cursor-pointer text-[var(--color-fg-mute)] hover:text-[var(--color-fg)]">
        ×
      </button>
    </div>
  );
}

function addMenuItems(kinds: readonly SectionKind[], onAdd: (type: SectionType) => void, more: readonly OverflowMenuItem[]): OverflowMenuItem[] {
  const sections = kinds.map((kind) => ({
    key: kind.type,
    label: kind.label,
    testId: `add-section-${kind.type}`,
    onSelect: () => { onAdd(kind.type); },
  }));

  return [...sections, ...more.map((item, index) => ({ ...item, separatorBefore: item.separatorBefore === true || (index === 0 && sections.length > 0) }))];
}

export function RecordSpec({ task, scope, onDescriptionChange, onSectionsChanged, moreAddItems = [], children }: RecordSpecProps) {
  const grouped = useMemo(() => groupSections(task.sections ?? []), [task.sections]);
  const [addingType, setAddingType] = useState<SectionType | null>(null);
  const edits = useSectionEdits(scope, task.id, onSectionsChanged);

  const shownKinds = SECTION_KINDS.filter((kind) => grouped.has(kind.type) || kind.type === addingType);
  const addableKinds = absentKinds(grouped).filter((kind) => kind.type !== addingType);
  const stopAdding = () => { setAddingType(null); };
  const addItems = addMenuItems(addableKinds, setAddingType, moreAddItems);

  return (
    <div className="space-y-5 pb-2" data-testid="spec-section">
      <InlineEditField
        label="Description"
        value={task.description ?? ""}
        placeholder="Add description…"
        multiline
        rows={4}
        onSave={onDescriptionChange}
        renderDisplay={(value) => <Prose value={value} />}
      />

      {shownKinds.map((kind) => {
        const items = grouped.get(kind.type) ?? [];
        const adding = kind.type === addingType;

        return kind.shape === "text" ? (
          <TextSection key={kind.type} kind={kind} section={items.at(0) ?? null} adding={adding} edits={edits} onAddDone={stopAdding} />
        ) : (
          <ListSection key={kind.type} kind={kind} items={items} adding={adding} edits={edits} onAddDone={stopAdding} />
        );
      })}

      {children}

      {edits.error && (
        <p role="alert" className="text-secondary text-[var(--color-err)]">
          {edits.error}
        </p>
      )}

      {edits.removed && (
        <RemovedNotice noun={edits.removed.kind.noun} onUndo={edits.undoRemove} onDismiss={edits.forgetRemoved} />
      )}

      <OverflowMenu
        label="Add section, relation or artifact"
        testId="add-section-menu"
        align="start"
        triggerClassName="-ml-2 cursor-pointer rounded-[var(--radius-md)] px-2 py-1 text-secondary text-[var(--color-fg-mute)] transition-colors hover:bg-[var(--color-bg-hover)] hover:text-[var(--color-fg)] aria-expanded:bg-[var(--color-bg-hover)]"
        trigger="+ Add"
        items={addItems}
      />
    </div>
  );
}
