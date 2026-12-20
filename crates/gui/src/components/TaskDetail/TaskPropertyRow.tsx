import { useState, type ReactNode } from "react";
import type { Level, Priority, Task } from "../../bindings";
import { errorMessage } from "../../query";
import { getPriorityIndicator } from "../../utils/taskPriority";
import { OverflowMenu, type OverflowMenuItem } from "../molecules/OverflowMenu";
import { LevelMark } from "../shared/LevelMark";
import { InlineEditField } from "./InlineEditField";
import { TaskSearchPicker } from "./TaskSearchPicker";
import {
  LEVEL_CHOICES,
  PRIORITY_CHOICES,
  choiceLabel,
  formatTags,
  parseTags,
  presentChip,
  type ChipPresentation,
  type PropertyChoice,
} from "./taskProperties";

export interface ParentRef {
  id: string;
  title: string;
  level: Level;
}

export interface TaskPropertyValues {
  level: Level;
  priority: Priority | null;
  parent: ParentRef | null;
  tags: readonly string[];
}

type Change<V> = (value: V) => void | Promise<void>;

interface TaskPropertyRowProps {
  values: TaskPropertyValues;
  tasks: readonly Task[];
  selfId?: string | null;
  onLevel: Change<Level>;
  onPriority: Change<Priority | null>;
  onParent: Change<string | null>;
  onTags: Change<string[]>;
  onOpenTask?: ((taskId: string) => void) | undefined;
}

function chipClassName(empty: boolean): string {
  const ink = empty ? "text-[var(--color-fg-mute)]" : "text-[var(--color-fg)]";
  return `inline-flex h-7 max-w-[18rem] cursor-pointer items-center gap-1.5 rounded-[var(--radius-md)] px-2 text-secondary transition-colors hover:bg-bg-hover aria-expanded:bg-bg-hover ${ink}`;
}

function ChipFace({ icon, chip }: { icon: ReactNode; chip: ChipPresentation }) {
  return (
    <>
      <span className="inline-flex w-3.5 flex-shrink-0 justify-center" aria-hidden="true">{icon}</span>
      <span className="min-w-0 truncate">{chip.text}</span>
    </>
  );
}

function PriorityIcon({ priority }: { priority: Priority | null }) {
  const indicator = getPriorityIndicator(priority);
  if (!indicator) return <span className="text-[var(--color-fg-faint)]">—</span>;
  return <span className={indicator.color}>{indicator.glyph}</span>;
}

function TagIcon() {
  return (
    <svg className="h-3.5 w-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round">
      <path d="M20.6 13.4 13.4 20.6a2 2 0 0 1-2.8 0L3 13V3h10l7.6 7.6a2 2 0 0 1 0 2.8Z" />
      <circle cx="7.5" cy="7.5" r="1.2" />
    </svg>
  );
}

function ParentIcon() {
  return (
    <svg className="h-3.5 w-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={1.8} strokeLinecap="round" strokeLinejoin="round">
      <path d="M9 14 4 9l5-5" />
      <path d="M4 9h10.5a5.5 5.5 0 0 1 0 11H11" />
    </svg>
  );
}

function ChoiceChip<V>({
  name,
  choices,
  value,
  icon,
  iconFor,
  testId,
  onChange,
}: {
  name: string;
  choices: readonly PropertyChoice<V>[];
  value: V;
  icon: ReactNode;
  iconFor: (value: V) => ReactNode;
  testId: string;
  onChange: (value: V) => void;
}) {
  const chip = presentChip(name, choiceLabel(choices, value));

  const items: OverflowMenuItem[] = choices.map((choice) => ({
    key: String(choice.value),
    label: choice.label,
    icon: iconFor(choice.value),
    checked: choice.value === value,
    testId: `${testId}-${String(choice.value)}`,
    onSelect: () => { onChange(choice.value); },
  }));

  return (
    <OverflowMenu
      items={items}
      align="start"
      label={`${name}: ${chip.empty ? "not set" : chip.text}`}
      triggerTitle={chip.action}
      triggerClassName={chipClassName(chip.empty)}
      trigger={<ChipFace icon={icon} chip={chip} />}
      testId={testId}
    />
  );
}

function ParentChip({
  parent,
  onPick,
  onRemove,
  onOpenTask,
}: {
  parent: ParentRef | null;
  onPick: () => void;
  onRemove: () => void;
  onOpenTask?: ((taskId: string) => void) | undefined;
}) {
  const chip = presentChip("Parent", parent?.title ?? null);

  if (!parent) {
    return (
      <button type="button" className={chipClassName(true)} title={chip.action} onClick={onPick} data-testid="property-parent">
        <ChipFace icon={<ParentIcon />} chip={chip} />
      </button>
    );
  }

  const items: OverflowMenuItem[] = [
    ...(onOpenTask ? [{ key: "open", label: "Open parent", onSelect: () => { onOpenTask(parent.id); } }] : []),
    { key: "change", label: "Change parent…", onSelect: onPick },
    { key: "remove", label: "Remove parent", onSelect: onRemove },
  ];

  return (
    <OverflowMenu
      items={items}
      align="start"
      label={`Parent: ${parent.title}`}
      triggerTitle={chip.action}
      triggerClassName={chipClassName(false)}
      trigger={<ChipFace icon={<LevelMark level={parent.level} className="h-3.5 w-3.5" />} chip={chip} />}
      testId="property-parent"
    />
  );
}

type Expanded = "parent" | "tags" | null;

export function TaskPropertyRow({ values, tasks, selfId = null, onLevel, onPriority, onParent, onTags, onOpenTask }: TaskPropertyRowProps) {
  const [expanded, setExpanded] = useState<Expanded>(null);
  const [error, setError] = useState<string | null>(null);

  const parentCandidates = tasks.filter((task) => task.id !== selfId && task.id !== values.parent?.id);
  const tagsChip = presentChip("Tags", formatTags(values.tags));

  const run = <V,>(change: Change<V>, value: V) => {
    setError(null);
    Promise.resolve(change(value)).catch((cause: unknown) => { setError(errorMessage(cause)); });
  };

  return (
    <div className="space-y-2" data-testid="task-properties">
      <div className="-mx-2 flex flex-wrap items-center gap-1">
        <ChoiceChip
          name="Level"
          choices={LEVEL_CHOICES}
          value={values.level}
          icon={<LevelMark level={values.level} className="h-3.5 w-3.5" />}
          iconFor={(level) => <LevelMark level={level} className="h-3.5 w-3.5" />}
          testId="property-level"
          onChange={(level) => { run(onLevel, level); }}
        />
        <ChoiceChip
          name="Priority"
          choices={PRIORITY_CHOICES}
          value={values.priority}
          icon={<PriorityIcon priority={values.priority} />}
          iconFor={(priority) => <PriorityIcon priority={priority} />}
          testId="property-priority"
          onChange={(priority) => { run(onPriority, priority); }}
        />
        <ParentChip
          parent={values.parent}
          onPick={() => { setExpanded("parent"); }}
          onRemove={() => { run(onParent, null); }}
          onOpenTask={onOpenTask}
        />
        <button type="button" className={chipClassName(tagsChip.empty)} title={tagsChip.action} onClick={() => { setExpanded("tags"); }} data-testid="property-tags">
          <ChipFace icon={<TagIcon />} chip={tagsChip} />
        </button>
      </div>

      {expanded === "parent" && (
        <TaskSearchPicker
          label="Search for a parent"
          candidates={parentCandidates}
          onCancel={() => { setExpanded(null); }}
          onPick={(task) => { setExpanded(null); run(onParent, task.id); }}
        />
      )}

      {expanded === "tags" && (
        <InlineEditField
          label="Tags"
          value={formatTags(values.tags)}
          placeholder="Tags, separated by commas"
          startInEditMode
          onCancel={() => { setExpanded(null); }}
          onSave={async (input) => {
            await onTags(parseTags(input));
            setExpanded(null);
          }}
        />
      )}

      {error && <p role="alert" className="text-secondary text-[var(--color-err)]">{error}</p>}
    </div>
  );
}
